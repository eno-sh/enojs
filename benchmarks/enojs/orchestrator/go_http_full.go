package main

import (
	"bytes"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"math"
	"net/http"
	"os"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
)

func cpuSeconds() float64 {
	var r syscall.Rusage
	if syscall.Getrusage(syscall.RUSAGE_SELF, &r) != nil {
		return 0
	}
	return float64(r.Utime.Sec) + float64(r.Utime.Usec)/1e6 + float64(r.Stime.Sec) + float64(r.Stime.Usec)/1e6
}

func percentile(xs []float64, p float64) float64 {
	if len(xs) == 0 {
		return 0
	}
	ys := append([]float64(nil), xs...)
	sort.Float64s(ys)
	k := int(math.Ceil(float64(len(ys))*p)) - 1
	if k < 0 {
		k = 0
	}
	if k >= len(ys) {
		k = len(ys) - 1
	}
	return ys[k]
}

func main() {
	caseID := flag.String("case", "S03", "S01|S02|S03|S04_1K|S04_64K|S05|S08_4K|S08_1M|S08_RANGE|APP06")
	conc := flag.Int("concurrency", 16, "concurrency")
	seconds := flag.Float64("duration", 10, "duration seconds")
	base := flag.String("url", "http://127.0.0.1:32000", "base url")
	flag.Parse()

	transport := &http.Transport{
		MaxIdleConns:        *conc,
		MaxIdleConnsPerHost: *conc,
		MaxConnsPerHost:     *conc,
		IdleConnTimeout:     30 * time.Second,
	}
	client := &http.Client{Transport: transport, Timeout: 10 * time.Second}

	pad1k := strings.Repeat("a", 800)
	pad64k := strings.Repeat("b", 64000)
	payload1k := []byte(fmt.Sprintf(`{"f01":1,"f02":"alpha","f03":1.5,"f04":true,"f05":2,"f06":"beta","f07":2.5,"f08":false,"f09":3,"f10":"gamma","f11":3.5,"f12":"%s"}`, pad1k))
	payload64k := []byte(fmt.Sprintf(`{"f01":1,"f02":"alpha","f03":1.5,"f04":true,"f05":2,"f06":"beta","f07":2.5,"f08":false,"f09":3,"f10":"gamma","f11":3.5,"f12":"%s"}`, pad64k))

	// Quick preflight check including invalid-input oracle where required.
	if *caseID == "S04_1K" || *caseID == "S04_64K" {
		r, err := client.Post(*base+"/validate", "application/json", strings.NewReader(`{"bad":true}`))
		if err != nil || r.StatusCode != 400 {
			panic(fmt.Sprintf("S04 invalid input oracle failed: err=%v status=%v", err, r))
		}
		r.Body.Close()
	} else if *caseID == "S05" {
		req, _ := http.NewRequest("GET", *base+"/mw", nil)
		r, err := client.Do(req)
		if err != nil || r.StatusCode != 400 {
			panic(fmt.Sprintf("S05 missing header oracle failed: err=%v", err))
		}
		r.Body.Close()
		req2, _ := http.NewRequest("GET", *base+"/mw", nil)
		req2.Header.Set("x-req-id", "test")
		req2.Header.Set("x-auth-token", "wrong")
		r2, err := client.Do(req2)
		if err != nil || r2.StatusCode != 401 {
			panic(fmt.Sprintf("S05 bad auth oracle failed: err=%v", err))
		}
		r2.Body.Close()
	}

	gate := make(chan struct{})
	deadline := time.Now().Add(time.Duration(*seconds * float64(time.Second)))
	var valid, failed atomic.Int64
	var errMu sync.Mutex
	errs := make([]string, 0, 20)
	allLat := make([][]float64, *conc)
	var wg sync.WaitGroup
	cpu0 := cpuSeconds()
	start := time.Now()

	for w := 0; w < *conc; w++ {
		wg.Add(1)
		go func(worker int) {
			defer wg.Done()
			<-gate
			local := make([]float64, 0, 1024)
			for seq := 0; time.Now().Before(deadline); seq++ {
				method := "GET"
				path := "/plain"
				var body io.Reader
				hdrs := map[string]string{}
				var check func(int, http.Header, []byte) bool

				switch *caseID {
				case "S01":
					check = func(s int, _ http.Header, b []byte) bool {
						return s == 200 && string(b) == "Hello, world!"
					}
				case "S02":
					id := fmt.Sprintf("%d-%d", worker, seq)
					path = "/json?id=" + id
					check = func(s int, _ http.Header, b []byte) bool {
						var v struct {
							ID      string `json:"id"`
							Message string `json:"message"`
						}
						return s == 200 && json.Unmarshal(b, &v) == nil && v.ID == id && v.Message == "hello"
					}
				case "S03":
					hit := (seq % 5) != 0 // 80% hits, 20% misses
					rIdx := (seq*37 + worker*13) % 1000
					routeName := "r" + strconv.Itoa(rIdx)
					if !hit {
						routeName = "missing_" + strconv.Itoa(rIdx)
					}
					itemID := seq % 100
					path = fmt.Sprintf("/routes/%s/items/%d?tag=v%d", routeName, itemID, worker)
					check = func(s int, _ http.Header, b []byte) bool {
						var v struct {
							Found   bool   `json:"found"`
							Route   string `json:"route"`
							ItemID  int    `json:"item_id"`
						}
						if hit {
							return s == 200 && json.Unmarshal(b, &v) == nil && v.Found && v.Route == routeName && v.ItemID == itemID
						}
						return s == 404 && json.Unmarshal(b, &v) == nil && !v.Found
					}
				case "S04_1K":
					method = "POST"
					path = "/validate"
					hdrs["content-type"] = "application/json"
					body = bytes.NewReader(payload1k)
					check = func(s int, _ http.Header, b []byte) bool {
						var v struct {
							OK  bool `json:"ok"`
							Sum int  `json:"sum"`
							Len int  `json:"len"`
						}
						return s == 200 && json.Unmarshal(b, &v) == nil && v.OK && v.Sum == 6 && v.Len == 800
					}
				case "S04_64K":
					method = "POST"
					path = "/validate"
					hdrs["content-type"] = "application/json"
					body = bytes.NewReader(payload64k)
					check = func(s int, _ http.Header, b []byte) bool {
						var v struct {
							OK  bool `json:"ok"`
							Sum int  `json:"sum"`
							Len int  `json:"len"`
						}
						return s == 200 && json.Unmarshal(b, &v) == nil && v.OK && v.Sum == 6 && v.Len == 64000
					}
				case "S05":
					id := fmt.Sprintf("req-%d-%d", worker, seq)
					path = "/mw"
					hdrs["x-req-id"] = id
					hdrs["x-auth-token"] = "bench-secret-20261229"
					check = func(s int, h http.Header, b []byte) bool {
						var v struct {
							OK bool   `json:"ok"`
							ID string `json:"id"`
						}
						return s == 200 && strings.Contains(h.Get("x-mw-order"), "1,2,3,4,5,6,7,8,9,10,") && json.Unmarshal(b, &v) == nil && v.OK && v.ID == id
					}
				case "S08_4K":
					path = "/files/4k"
					check = func(s int, _ http.Header, b []byte) bool {
						return s == 200 && len(b) == 4096 && b[0] == 65 && b[4095] == 65
					}
				case "S08_1M":
					path = "/files/1m"
					check = func(s int, _ http.Header, b []byte) bool {
						return s == 200 && len(b) == 1048576
					}
				case "S08_RANGE":
					path = "/files/1m"
					hdrs["range"] = "bytes=1024-5119"
					check = func(s int, h http.Header, b []byte) bool {
						return s == 206 && len(b) == 4096 && strings.HasPrefix(h.Get("content-range"), "bytes 1024-5119/")
					}
				case "APP06":
					path = fmt.Sprintf("/gateway?seq=%d", seq)
					check = func(s int, _ http.Header, b []byte) bool {
						var v struct {
							OK bool `json:"ok"`
						}
						return s == 200 && json.Unmarshal(b, &v) == nil && v.OK
					}
				default:
					panic("unknown case: " + *caseID)
				}

				req, err := http.NewRequest(method, *base+path, body)
				ok := false
				t0 := time.Now()
				if err == nil {
					for k, v := range hdrs {
						req.Header.Set(k, v)
					}
					resp, err2 := client.Do(req)
					err = err2
					if err == nil {
						b, err3 := io.ReadAll(resp.Body)
						resp.Body.Close()
						err = err3
						if err == nil {
							ok = check(resp.StatusCode, resp.Header, b)
						}
					}
				}
				local = append(local, float64(time.Since(t0).Nanoseconds())/1e6)
				if err != nil {
					failed.Add(1)
					errMu.Lock()
					if len(errs) < 20 {
						errs = append(errs, err.Error())
					}
					errMu.Unlock()
				} else if ok {
					valid.Add(1)
				} else {
					failed.Add(1)
					errMu.Lock()
					if len(errs) < 20 {
						errs = append(errs, "validation failed")
					}
					errMu.Unlock()
				}
			}
			allLat[worker] = local
		}(w)
	}
	close(gate)
	wg.Wait()
	elapsed := time.Since(start).Seconds()
	transport.CloseIdleConnections()
	cpu := cpuSeconds() - cpu0
	var lat []float64
	for _, xs := range allLat {
		lat = append(lat, xs...)
	}
	n := valid.Load() + failed.Load()
	errPct := 0.0
	if n > 0 {
		errPct = 100 * float64(failed.Load()) / float64(n)
	}
	_ = json.NewEncoder(os.Stdout).Encode(map[string]any{
		"case":                         *caseID,
		"concurrency":                  *conc,
		"elapsed_seconds":              elapsed,
		"operations":                   n,
		"valid_operations":             valid.Load(),
		"failed_operations":            failed.Load(),
		"primary_value":                float64(valid.Load()) / elapsed,
		"error_percent":                errPct,
		"p50_ms":                       percentile(lat, 0.50),
		"p95_ms":                       percentile(lat, 0.95),
		"p99_ms":                       percentile(lat, 0.99),
		"max_ms":                       percentile(lat, 1.0),
		"client_cpu_seconds":           cpu,
		"client_cpu_percent_of_4_cores": 100 * cpu / (elapsed * 4),
		"go_version":                   runtime.Version(),
		"errors":                       errs,
		"valid":                        n > 0 && failed.Load() == 0,
	})
}
