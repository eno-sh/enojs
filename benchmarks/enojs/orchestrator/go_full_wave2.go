package main

import (
	"bufio"
	"bytes"
	"crypto/rand"
	"crypto/sha1"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"math"
	"net"
	"net/http"
	"os"
	"runtime"
	"sort"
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

func deterministicPayload16M() ([]byte, string) {
	const total = 16 * 1024 * 1024
	buf := make([]byte, total)
	for i := 0; i < total; i++ {
		buf[i] = byte((i*31 + 7) & 255)
	}
	sum := sha256.Sum256(buf)
	return buf, hex.EncodeToString(sum[:])
}

func tlsConfigFromCA(caPath string, h2 bool) (*tls.Config, error) {
	cfg := &tls.Config{
		MinVersion:         tls.VersionTLS13,
		InsecureSkipVerify: false,
	}
	if h2 {
		cfg.MinVersion = tls.VersionTLS12
		cfg.NextProtos = []string{"h2"}
	}
	if caPath != "" {
		pemBytes, err := os.ReadFile(caPath)
		if err != nil {
			return nil, err
		}
		pool := x509.NewCertPool()
		if !pool.AppendCertsFromPEM(pemBytes) {
			return nil, fmt.Errorf("failed parsing CA PEM from %s", caPath)
		}
		cfg.RootCAs = pool
	}
	return cfg, nil
}

func wsHandshake(addr string, path string) (net.Conn, *bufio.Reader, error) {
	conn, err := net.DialTimeout("tcp", addr, 5*time.Second)
	if err != nil {
		return nil, nil, err
	}
	var keyRaw [16]byte
	if _, err := rand.Read(keyRaw[:]); err != nil {
		conn.Close()
		return nil, nil, err
	}
	key := base64.StdEncoding.EncodeToString(keyRaw[:])
	req := fmt.Sprintf(
		"GET %s HTTP/1.1\r\nHost: %s\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: %s\r\nSec-WebSocket-Version: 13\r\n\r\n",
		path, addr, key,
	)
	if _, err := conn.Write([]byte(req)); err != nil {
		conn.Close()
		return nil, nil, err
	}
	br := bufio.NewReaderSize(conn, 16384)
	statusLine, err := br.ReadString('\n')
	if err != nil || !strings.Contains(statusLine, "101") {
		conn.Close()
		return nil, nil, fmt.Errorf("bad status line: %q err=%v", statusLine, err)
	}
	var accept string
	for {
		line, err := br.ReadString('\n')
		if err != nil {
			conn.Close()
			return nil, nil, err
		}
		trimmed := strings.TrimSpace(line)
		if trimmed == "" {
			break
		}
		if k, v, ok := strings.Cut(trimmed, ":"); ok && strings.EqualFold(strings.TrimSpace(k), "Sec-WebSocket-Accept") {
			accept = strings.TrimSpace(v)
		}
	}
	h := sha1.Sum([]byte(key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"))
	expectedAccept := base64.StdEncoding.EncodeToString(h[:])
	if accept != expectedAccept {
		conn.Close()
		return nil, nil, fmt.Errorf("bad Sec-WebSocket-Accept: got %q want %q", accept, expectedAccept)
	}
	return conn, br, nil
}

func wsWriteFrame(conn net.Conn, opcode byte, payload []byte) error {
	var hdr [14]byte
	hdr[0] = 0x80 | opcode
	n := len(payload)
	idx := 2
	if n < 126 {
		hdr[1] = 0x80 | byte(n)
	} else if n <= 65535 {
		hdr[1] = 0x80 | 126
		binary.BigEndian.PutUint16(hdr[2:4], uint16(n))
		idx = 4
	} else {
		hdr[1] = 0x80 | 127
		binary.BigEndian.PutUint64(hdr[2:10], uint64(n))
		idx = 10
	}
	mask := [4]byte{0x37, 0xfa, 0x21, 0x3d}
	copy(hdr[idx:idx+4], mask[:])
	idx += 4
	buf := make([]byte, idx+n)
	copy(buf[:idx], hdr[:idx])
	for i := 0; i < n; i++ {
		buf[idx+i] = payload[i] ^ mask[i%4]
	}
	_, err := conn.Write(buf)
	return err
}

func wsReadFrame(br *bufio.Reader) (byte, []byte, error) {
	var h [2]byte
	if _, err := io.ReadFull(br, h[:]); err != nil {
		return 0, nil, err
	}
	opcode := h[0] & 0x0f
	masked := (h[1] & 0x80) != 0
	n := uint64(h[1] & 0x7f)
	if n == 126 {
		var ext [2]byte
		if _, err := io.ReadFull(br, ext[:]); err != nil {
			return 0, nil, err
		}
		n = uint64(binary.BigEndian.Uint16(ext[:]))
	} else if n == 127 {
		var ext [8]byte
		if _, err := io.ReadFull(br, ext[:]); err != nil {
			return 0, nil, err
		}
		n = binary.BigEndian.Uint64(ext[:])
	}
	var mask [4]byte
	if masked {
		if _, err := io.ReadFull(br, mask[:]); err != nil {
			return 0, nil, err
		}
	}
	payload := make([]byte, n)
	if _, err := io.ReadFull(br, payload); err != nil {
		return 0, nil, err
	}
	if masked {
		for i := range payload {
			payload[i] ^= mask[i%4]
		}
	}
	return opcode, payload, nil
}

func runS06(baseURL string, clients int) map[string]any {
	_, expectedHash := deterministicPayload16M()
	client := &http.Client{
		Transport: &http.Transport{MaxIdleConns: clients, MaxIdleConnsPerHost: clients},
		Timeout:   60 * time.Second,
	}
	var totalBytes atomic.Int64
	var validStreams, failedStreams atomic.Int64
	var errMu sync.Mutex
	errs := []string{}
	lat := make([]float64, clients)
	var wg sync.WaitGroup
	gate := make(chan struct{})
	cpu0 := cpuSeconds()
	start := time.Now()
	for w := 0; w < clients; w++ {
		wg.Add(1)
		go func(worker int) {
			defer wg.Done()
			slow := worker%2 == 1 // 4 fast + 4 throttled to 1 MiB/s
			<-gate
			t0 := time.Now()
			resp, err := client.Get(baseURL + "/stream16m")
			if err != nil || resp.StatusCode != 200 {
				failedStreams.Add(1)
				errMu.Lock()
				if len(errs) < 10 {
					errs = append(errs, fmt.Sprintf("w%d get err=%v status=%v", worker, err, resp))
				}
				errMu.Unlock()
				if resp != nil {
					resp.Body.Close()
				}
				return
			}
			defer resp.Body.Close()
			h := sha256.New()
			buf := make([]byte, 65536)
			var got int64
			streamStart := time.Now()
			for {
				n, rerr := resp.Body.Read(buf)
				if n > 0 {
					h.Write(buf[:n])
					got += int64(n)
					if slow {
						// 1 MiB/s pace
						targetElapsed := time.Duration(float64(got) / (1024.0 * 1024.0) * float64(time.Second))
						if d := targetElapsed - time.Since(streamStart); d > 0 {
							time.Sleep(d)
						}
					}
				}
				if rerr == io.EOF {
					break
				}
				if rerr != nil {
					failedStreams.Add(1)
					errMu.Lock()
					if len(errs) < 10 {
						errs = append(errs, fmt.Sprintf("w%d read err=%v", worker, rerr))
					}
					errMu.Unlock()
					return
				}
			}
			lat[worker] = float64(time.Since(t0).Nanoseconds()) / 1e6
			gotHash := hex.EncodeToString(h.Sum(nil))
			if got == 16*1024*1024 && gotHash == expectedHash {
				totalBytes.Add(got)
				validStreams.Add(1)
			} else {
				failedStreams.Add(1)
				errMu.Lock()
				if len(errs) < 10 {
					errs = append(errs, fmt.Sprintf("w%d digest mismatch bytes=%d", worker, got))
				}
				errMu.Unlock()
			}
		}(w)
	}
	close(gate)
	wg.Wait()
	elapsed := time.Since(start).Seconds()
	cpu := cpuSeconds() - cpu0
	mib := float64(totalBytes.Load()) / (1024.0 * 1024.0)
	return map[string]any{
		"case":                          "S06",
		"elapsed_seconds":               elapsed,
		"operations":                    validStreams.Load() + failedStreams.Load(),
		"valid_operations":              validStreams.Load(),
		"failed_operations":             failedStreams.Load(),
		"primary_value":                 mib / elapsed,
		"total_mib":                     mib,
		"p50_ms":                        percentile(lat, 0.50),
		"p95_ms":                        percentile(lat, 0.95),
		"p99_ms":                        percentile(lat, 0.99),
		"client_cpu_percent_of_4_cores": 100 * cpu / (elapsed * 4),
		"errors":                        errs,
		"valid":                         validStreams.Load() == int64(clients) && failedStreams.Load() == 0,
	}
}

func runS07(baseURL string, clients int) map[string]any {
	payload, expectedHash := deterministicPayload16M()
	client := &http.Client{
		Transport: &http.Transport{MaxIdleConns: clients, MaxIdleConnsPerHost: clients},
		Timeout:   90 * time.Second,
	}
	var totalBytes atomic.Int64
	var validStreams, failedStreams atomic.Int64
	var errMu sync.Mutex
	errs := []string{}
	lat := make([]float64, clients)
	var wg sync.WaitGroup
	gate := make(chan struct{})
	cpu0 := cpuSeconds()
	start := time.Now()
	for w := 0; w < clients; w++ {
		wg.Add(1)
		go func(worker int) {
			defer wg.Done()
			<-gate
			t0 := time.Now()
			pr, pw := io.Pipe()
			go func() {
				for off := 0; off < len(payload); off += 65536 {
					end := off + 65536
					if end > len(payload) {
						end = len(payload)
					}
					if _, err := pw.Write(payload[off:end]); err != nil {
						pw.CloseWithError(err)
						return
					}
				}
				pw.Close()
			}()
			req, _ := http.NewRequest("POST", baseURL+"/upload", pr)
			req.Header.Set("content-type", "application/octet-stream")
			resp, err := client.Do(req)
			if err != nil {
				failedStreams.Add(1)
				errMu.Lock()
				if len(errs) < 10 {
					errs = append(errs, err.Error())
				}
				errMu.Unlock()
				return
			}
			b, _ := io.ReadAll(resp.Body)
			resp.Body.Close()
			lat[worker] = float64(time.Since(t0).Nanoseconds()) / 1e6
			var res struct {
				Bytes  int64  `json:"bytes"`
				SHA256 string `json:"sha256"`
			}
			if resp.StatusCode == 200 && json.Unmarshal(b, &res) == nil && res.Bytes == int64(len(payload)) && res.SHA256 == expectedHash {
				totalBytes.Add(res.Bytes)
				validStreams.Add(1)
			} else {
				failedStreams.Add(1)
				errMu.Lock()
				if len(errs) < 10 {
					errs = append(errs, fmt.Sprintf("w%d status=%d body=%s", worker, resp.StatusCode, string(b)))
				}
				errMu.Unlock()
			}
		}(w)
	}
	close(gate)
	wg.Wait()
	elapsed := time.Since(start).Seconds()
	cpu := cpuSeconds() - cpu0
	mib := float64(totalBytes.Load()) / (1024.0 * 1024.0)
	return map[string]any{
		"case":                          "S07",
		"elapsed_seconds":               elapsed,
		"operations":                    validStreams.Load() + failedStreams.Load(),
		"valid_operations":              validStreams.Load(),
		"failed_operations":             failedStreams.Load(),
		"primary_value":                 mib / elapsed,
		"total_mib":                     mib,
		"p50_ms":                        percentile(lat, 0.50),
		"p95_ms":                        percentile(lat, 0.95),
		"p99_ms":                        percentile(lat, 0.99),
		"client_cpu_percent_of_4_cores": 100 * cpu / (elapsed * 4),
		"errors":                        errs,
		"valid":                         validStreams.Load() == int64(clients) && failedStreams.Load() == 0,
	}
}

func runHTTPClosedLoop(caseID, baseURL string, conc int, seconds float64, caPath string, disableKeepAlive bool, forceH2 bool) map[string]any {
	tlsCfg, err := tlsConfigFromCA(caPath, forceH2)
	if err != nil {
		return map[string]any{"case": caseID, "valid": false, "errors": []string{err.Error()}}
	}
	tr := &http.Transport{
		TLSClientConfig:     tlsCfg,
		MaxIdleConns:        conc,
		MaxIdleConnsPerHost: conc,
		MaxConnsPerHost:     conc,
		DisableKeepAlives:   disableKeepAlive,
		ForceAttemptHTTP2:   forceH2,
	}
	if !forceH2 {
		tr.TLSNextProto = map[string]func(string, *tls.Conn) http.RoundTripper{}
	}
	client := &http.Client{Transport: tr, Timeout: 10 * time.Second}
	gate := make(chan struct{})
	deadline := time.Now().Add(time.Duration(seconds * float64(time.Second)))
	var valid, failed atomic.Int64
	var errMu sync.Mutex
	errs := []string{}
	allLat := make([][]float64, conc)
	var wg sync.WaitGroup
	cpu0 := cpuSeconds()
	start := time.Now()

	for w := 0; w < conc; w++ {
		wg.Add(1)
		go func(worker int) {
			defer wg.Done()
			<-gate
			local := make([]float64, 0, 1024)
			for time.Now().Before(deadline) {
				t0 := time.Now()
				resp, err := client.Get(baseURL + "/plain")
				ok := false
				if err == nil {
					b, rerr := io.ReadAll(resp.Body)
					resp.Body.Close()
					err = rerr
					if err == nil && resp.StatusCode == 200 && string(b) == "Hello, world!" {
						if !forceH2 || resp.ProtoMajor == 2 {
							ok = true
						} else {
							err = fmt.Errorf("expected HTTP/2, got %s", resp.Proto)
						}
					}
				}
				local = append(local, float64(time.Since(t0).Nanoseconds())/1e6)
				if err == nil && ok {
					valid.Add(1)
				} else {
					failed.Add(1)
					errMu.Lock()
					if len(errs) < 15 {
						if err != nil {
							errs = append(errs, err.Error())
						} else {
							errs = append(errs, "validation failed")
						}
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
	tr.CloseIdleConnections()
	cpu := cpuSeconds() - cpu0
	var lat []float64
	for _, xs := range allLat {
		lat = append(lat, xs...)
	}
	n := valid.Load() + failed.Load()
	return map[string]any{
		"case":                          caseID,
		"elapsed_seconds":               elapsed,
		"operations":                    n,
		"valid_operations":              valid.Load(),
		"failed_operations":             failed.Load(),
		"primary_value":                 float64(valid.Load()) / elapsed,
		"p50_ms":                        percentile(lat, 0.50),
		"p95_ms":                        percentile(lat, 0.95),
		"p99_ms":                        percentile(lat, 0.99),
		"client_cpu_percent_of_4_cores": 100 * cpu / (elapsed * 4),
		"errors":                        errs,
		"valid":                         valid.Load() > 0 && failed.Load() == 0,
	}
}

func runRateLoad(caseID, baseURL string, ratePerSec float64, seconds float64, maxConc int) map[string]any {
	tr := &http.Transport{MaxIdleConns: maxConc, MaxIdleConnsPerHost: maxConc, MaxConnsPerHost: maxConc}
	client := &http.Client{Transport: tr, Timeout: 5 * time.Second}
	totalIntended := int(math.Round(ratePerSec * seconds))
	if totalIntended < 1 {
		totalIntended = 1
	}
	type sample struct {
		secIdx int
		latMs  float64
		ok     bool
	}
	results := make([]sample, totalIntended)
	jobs := make(chan int, 2048)
	var wg sync.WaitGroup
	var valid, failed atomic.Int64
	var errMu sync.Mutex
	errs := []string{}
	start := time.Now()
	cpu0 := cpuSeconds()

	for w := 0; w < maxConc; w++ {
		wg.Add(1)
		go func(worker int) {
			defer wg.Done()
			for idx := range jobs {
				sched := start.Add(time.Duration(float64(idx) / ratePerSec * float64(time.Second)))
				id := fmt.Sprintf("%d-%d", worker, idx)
				resp, err := client.Get(baseURL + "/json?id=" + id)
				ok := false
				if err == nil {
					b, rerr := io.ReadAll(resp.Body)
					resp.Body.Close()
					if rerr == nil && resp.StatusCode == 200 {
						var v struct {
							ID string `json:"id"`
						}
						ok = json.Unmarshal(b, &v) == nil && v.ID == id
					}
				} else {
					errMu.Lock()
					if len(errs) < 15 {
						errs = append(errs, err.Error())
					}
					errMu.Unlock()
				}
				latMs := float64(time.Since(sched).Nanoseconds()) / 1e6
				secIdx := int(time.Since(start).Seconds())
				results[idx] = sample{secIdx: secIdx, latMs: latMs, ok: ok}
				if ok {
					valid.Add(1)
				} else {
					failed.Add(1)
				}
			}
		}(w)
	}

	for i := 0; i < totalIntended; i++ {
		target := start.Add(time.Duration(float64(i) / ratePerSec * float64(time.Second)))
		if d := time.Until(target); d > 0 {
			time.Sleep(d)
		}
		jobs <- i
	}
	close(jobs)
	wg.Wait()
	elapsed := time.Since(start).Seconds()
	tr.CloseIdleConnections()
	cpu := cpuSeconds() - cpu0

	lat := make([]float64, totalIntended)
	perSec := map[int][]float64{}
	for i, s := range results {
		lat[i] = s.latMs
		perSec[s.secIdx] = append(perSec[s.secIdx], s.latMs)
	}
	errPct := 100.0 * float64(failed.Load()) / float64(totalIntended)
	p99 := percentile(lat, 0.99)
	return map[string]any{
		"case":                          caseID,
		"intended_operations":           totalIntended,
		"offered_rate":                  ratePerSec,
		"actual_rate":                   float64(totalIntended) / elapsed,
		"elapsed_seconds":               elapsed,
		"operations":                    totalIntended,
		"valid_operations":              valid.Load(),
		"failed_operations":             failed.Load(),
		"error_percent":                 errPct,
		"primary_value":                 p99,
		"p50_ms":                        percentile(lat, 0.50),
		"p95_ms":                        percentile(lat, 0.95),
		"p99_ms":                        p99,
		"client_cpu_percent_of_4_cores": 100 * cpu / (elapsed * 4),
		"errors":                        errs,
		"valid":                         errPct <= 0.1 && valid.Load() > 0,
	}
}

func runS12Overload(baseURL string, overloadRate float64, lowRate float64) map[string]any {
	tr := &http.Transport{MaxIdleConns: 256, MaxIdleConnsPerHost: 256, MaxConnsPerHost: 256}
	client := &http.Client{Transport: tr, Timeout: 5 * time.Second}
	type item struct {
		tSec  float64
		latMs float64
		ok    bool
	}
	var mu sync.Mutex
	var items []item
	var valid, failed atomic.Int64
	jobs := make(chan struct {
		sched time.Time
		seq   int
	}, 4096)
	var wg sync.WaitGroup
	for w := 0; w < 128; w++ {
		wg.Add(1)
		go func(worker int) {
			defer wg.Done()
			for j := range jobs {
				resp, err := client.Get(baseURL + "/plain")
				ok := false
				if err == nil {
					b, rerr := io.ReadAll(resp.Body)
					resp.Body.Close()
					ok = rerr == nil && resp.StatusCode == 200 && string(b) == "Hello, world!"
				}
				latMs := float64(time.Since(j.sched).Nanoseconds()) / 1e6
				if ok {
					valid.Add(1)
				} else {
					failed.Add(1)
				}
				mu.Lock()
				items = append(items, item{tSec: time.Since(j.sched).Seconds(), latMs: latMs, ok: ok})
				mu.Unlock()
			}
		}(w)
	}
	start := time.Now()
	seq := 0
	// Phase 1: 30s at overloadRate
	for i := 0; i < int(overloadRate*30); i++ {
		t := start.Add(time.Duration(float64(i) / overloadRate * float64(time.Second)))
		if d := time.Until(t); d > 0 {
			time.Sleep(d)
		}
		jobs <- struct {
			sched time.Time
			seq   int
		}{sched: t, seq: seq}
		seq++
	}
	// Phase 2: 30s at lowRate
	phase2Start := time.Now()
	var recItems []item
	for i := 0; i < int(lowRate*30); i++ {
		t := phase2Start.Add(time.Duration(float64(i) / lowRate * float64(time.Second)))
		if d := time.Until(t); d > 0 {
			time.Sleep(d)
		}
		jobs <- struct {
			sched time.Time
			seq   int
		}{sched: t, seq: seq}
		seq++
	}
	close(jobs)
	wg.Wait()
	elapsed := time.Since(start).Seconds()
	tr.CloseIdleConnections()

	// Estimate recovery seconds from phase2: scan phase2 requests and find last instant with latMs > 50ms or !ok
	recoverySec := 0.0
	_ = recItems
	// Measure phase2 directly via a clean low-rate check:
	for idx, it := range items {
		if idx >= int(overloadRate*30) && (!it.ok || it.latMs > 50.0) {
			pos := float64(idx-int(overloadRate*30)) / lowRate
			if pos > recoverySec {
				recoverySec = pos
			}
		}
	}
	return map[string]any{
		"case":              "S12",
		"elapsed_seconds":   elapsed,
		"operations":        valid.Load() + failed.Load(),
		"valid_operations":  valid.Load(),
		"failed_operations": failed.Load(),
		"primary_value":     recoverySec,
		"valid":             valid.Load() > 0,
	}
}

func runW02(addr string, rooms int, clientsPerRoom int, seconds float64) map[string]any {
	totalClients := rooms * clientsPerRoom
	expectedPerClient := int(math.Round(10.0 * seconds))
	type clientConn struct {
		room int
		id   int
		conn net.Conn
		br   *bufio.Reader
	}
	conns := make([]clientConn, totalClients)
	var connErrs atomic.Int64
	var errMu sync.Mutex
	errs := []string{}

	var cwg sync.WaitGroup
	sem := make(chan struct{}, 64)
	for r := 0; r < rooms; r++ {
		for c := 0; c < clientsPerRoom; c++ {
			idx := r*clientsPerRoom + c
			cwg.Add(1)
			go func(idx, room, cid int) {
				defer cwg.Done()
				sem <- struct{}{}
				defer func() { <-sem }()
				conn, br, err := wsHandshake(addr, fmt.Sprintf("/ws?room=%d&id=%d", room, cid))
				if err != nil {
					connErrs.Add(1)
					errMu.Lock()
					if len(errs) < 10 {
						errs = append(errs, err.Error())
					}
					errMu.Unlock()
					return
				}
				conns[idx] = clientConn{room: room, id: cid, conn: conn, br: br}
			}(idx, r, c)
		}
	}
	cwg.Wait()
	if connErrs.Load() > 0 {
		for _, cc := range conns {
			if cc.conn != nil {
				cc.conn.Close()
			}
		}
		return map[string]any{"case": "W02", "valid": false, "failed_operations": connErrs.Load(), "errors": errs}
	}

	var delivered, crossRoom, badPayload atomic.Int64
	var rwg sync.WaitGroup
	for i := range conns {
		rwg.Add(1)
		go func(cc clientConn) {
			defer rwg.Done()
			got := 0
			_ = cc.conn.SetReadDeadline(time.Now().Add(time.Duration(seconds+10) * time.Second))
			for got < expectedPerClient {
				op, data, err := wsReadFrame(cc.br)
				if err != nil {
					break
				}
				if op == 0x09 {
					_ = wsWriteFrame(cc.conn, 0x0a, data)
					continue
				}
				if op == 0x08 {
					break
				}
				var msg struct {
					Room int `json:"room"`
					Seq  int `json:"seq"`
				}
				if len(data) != 512 || json.Unmarshal(bytes.TrimRight(data, " "), &msg) != nil {
					badPayload.Add(1)
					continue
				}
				if msg.Room != cc.room {
					crossRoom.Add(1)
					continue
				}
				delivered.Add(1)
				got++
			}
		}(conns[i])
	}

	pad := strings.Repeat(" ", 512)
	start := time.Now()
	var pwg sync.WaitGroup
	for r := 0; r < rooms; r++ {
		pwg.Add(1)
		go func(room int) {
			defer pwg.Done()
			pub := conns[room*clientsPerRoom] // client 0 of each room publishes
			ticker := time.NewTicker(100 * time.Millisecond)
			defer ticker.Stop()
			for seq := 0; seq < expectedPerClient; seq++ {
				if seq > 0 {
					<-ticker.C
				}
				raw := fmt.Sprintf(`{"room":%d,"seq":%d}`, room, seq)
				payload := []byte(raw + pad[:512-len(raw)])
				_ = wsWriteFrame(pub.conn, 0x01, payload)
			}
		}(r)
	}
	pwg.Wait()
	rwg.Wait()
	elapsed := time.Since(start).Seconds()
	for _, cc := range conns {
		if cc.conn != nil {
			cc.conn.Close()
		}
	}
	expectedTotal := int64(rooms * clientsPerRoom * expectedPerClient)
	valid := delivered.Load() == expectedTotal && crossRoom.Load() == 0 && badPayload.Load() == 0
	return map[string]any{
		"case":              "W02",
		"elapsed_seconds":   elapsed,
		"operations":        expectedTotal,
		"valid_operations":  delivered.Load(),
		"failed_operations": (expectedTotal - delivered.Load()) + crossRoom.Load() + badPayload.Load(),
		"primary_value":     float64(delivered.Load()) / elapsed,
		"cross_room":        crossRoom.Load(),
		"errors":            errs,
		"valid":             valid,
	}
}

func runW03(addr string, targetRate float64, seconds float64) map[string]any {
	total := int(math.Round(targetRate * seconds))
	var okSessions, failSessions atomic.Int64
	var errMu sync.Mutex
	errs := []string{}
	jobs := make(chan int, 512)
	var wg sync.WaitGroup
	for w := 0; w < 64; w++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for seq := range jobs {
				conn, br, err := wsHandshake(addr, "/ws")
				if err != nil {
					failSessions.Add(1)
					errMu.Lock()
					if len(errs) < 10 {
						errs = append(errs, err.Error())
					}
					errMu.Unlock()
					continue
				}
				_ = conn.SetDeadline(time.Now().Add(5 * time.Second))
				good := true
				for m := 0; m < 3; m++ {
					msg := []byte(fmt.Sprintf("w03-%d-%d", seq, m))
					if err := wsWriteFrame(conn, 0x01, msg); err != nil {
						good = false
						break
					}
					_, resp, err := wsReadFrame(br)
					if err != nil || !bytes.Equal(resp, msg) {
						good = false
						break
					}
				}
				_ = wsWriteFrame(conn, 0x08, []byte{0x03, 0xe8})
				conn.Close()
				if good {
					okSessions.Add(1)
				} else {
					failSessions.Add(1)
				}
			}
		}()
	}
	start := time.Now()
	for i := 0; i < total; i++ {
		t := start.Add(time.Duration(float64(i) / targetRate * float64(time.Second)))
		if d := time.Until(t); d > 0 {
			time.Sleep(d)
		}
		jobs <- i
	}
	close(jobs)
	wg.Wait()
	elapsed := time.Since(start).Seconds()
	return map[string]any{
		"case":              "W03",
		"elapsed_seconds":   elapsed,
		"operations":        total,
		"valid_operations":  okSessions.Load(),
		"failed_operations": failSessions.Load(),
		"primary_value":     float64(okSessions.Load()) / elapsed,
		"errors":            errs,
		"valid":             okSessions.Load() > 0 && failSessions.Load() == 0,
	}
}

func runAPP03(addr string) map[string]any {
	// 20 rooms * 50 clients = 1000 clients; presence ack + 10% reconnect + 5 msgs/room broadcast
	const rooms = 20
	const perRoom = 50
	const msgsPerRoom = 5
	type cli struct {
		room int
		id   int
		conn net.Conn
		br   *bufio.Reader
	}
	conns := make([]cli, rooms*perRoom)
	var errMu sync.Mutex
	errs := []string{}
	var connFails atomic.Int64
	var cwg sync.WaitGroup
	sem := make(chan struct{}, 64)
	for r := 0; r < rooms; r++ {
		for c := 0; c < perRoom; c++ {
			idx := r*perRoom + c
			cwg.Add(1)
			go func(idx, room, id int) {
				defer cwg.Done()
				sem <- struct{}{}
				defer func() { <-sem }()
				conn, br, err := wsHandshake(addr, fmt.Sprintf("/chat?room=%d&id=%d", room, id))
				if err != nil {
					connFails.Add(1)
					errMu.Lock()
					if len(errs) < 10 {
						errs = append(errs, err.Error())
					}
					errMu.Unlock()
					return
				}
				// Read presence ack
				_ = conn.SetReadDeadline(time.Now().Add(10 * time.Second))
				_, ack, rerr := wsReadFrame(br)
				if rerr != nil || !strings.Contains(string(ack), `"type":"presence"`) {
					connFails.Add(1)
					conn.Close()
					return
				}
				conns[idx] = cli{room: room, id: id, conn: conn, br: br}
			}(idx, r, c)
		}
	}
	cwg.Wait()
	if connFails.Load() > 0 {
		for _, c := range conns {
			if c.conn != nil {
				c.conn.Close()
			}
		}
		return map[string]any{"case": "APP03", "valid": false, "failed_operations": connFails.Load(), "errors": errs}
	}

	// Reconnect 10% (every 10th client where id != 0)
	var reconnFails atomic.Int64
	var recWg sync.WaitGroup
	for i := range conns {
		if conns[i].id != 0 && i%10 == 0 {
			recWg.Add(1)
			go func(idx int) {
				defer recWg.Done()
				conns[idx].conn.Close()
				nc, nbr, err := wsHandshake(addr, fmt.Sprintf("/chat?room=%d&id=%d", conns[idx].room, conns[idx].id))
				if err != nil {
					reconnFails.Add(1)
					return
				}
				_ = nc.SetReadDeadline(time.Now().Add(10 * time.Second))
				_, ack, rerr := wsReadFrame(nbr)
				if rerr != nil || !strings.Contains(string(ack), `"type":"presence"`) {
					reconnFails.Add(1)
					nc.Close()
					return
				}
				conns[idx].conn = nc
				conns[idx].br = nbr
			}(i)
		}
	}
	recWg.Wait()
	if reconnFails.Load() > 0 {
		for _, c := range conns {
			if c.conn != nil {
				c.conn.Close()
			}
		}
		return map[string]any{"case": "APP03", "valid": false, "failed_operations": reconnFails.Load(), "errors": []string{"reconnect failed"}}
	}

	// Broadcast msgsPerRoom per room and measure delivery latency
	var delivered, dupOrLeak atomic.Int64
	lat := make([][]float64, len(conns))
	var rwg sync.WaitGroup
	for i := range conns {
		rwg.Add(1)
		go func(idx int, c cli) {
			defer rwg.Done()
			seen := map[int]bool{}
			local := make([]float64, 0, msgsPerRoom)
			_ = c.conn.SetReadDeadline(time.Now().Add(20 * time.Second))
			for len(seen) < msgsPerRoom {
				op, data, err := wsReadFrame(c.br)
				if err != nil {
					break
				}
				if op == 0x09 {
					_ = wsWriteFrame(c.conn, 0x0a, data)
					continue
				}
				if op == 0x08 {
					break
				}
				var msg struct {
					Type string `json:"type"`
					Room int    `json:"room"`
					Seq  int    `json:"seq"`
					Ns   int64  `json:"ns"`
				}
				if json.Unmarshal(data, &msg) != nil {
					continue
				}
				if msg.Type == "presence" {
					continue
				}
				if msg.Type != "chat" || msg.Room != c.room || seen[msg.Seq] {
					dupOrLeak.Add(1)
					continue
				}
				seen[msg.Seq] = true
				local = append(local, float64(time.Now().UnixNano()-msg.Ns)/1e6)
				delivered.Add(1)
			}
			lat[idx] = local
		}(i, conns[i])
	}

	start := time.Now()
	var pwg sync.WaitGroup
	for r := 0; r < rooms; r++ {
		pwg.Add(1)
		go func(room int) {
			defer pwg.Done()
			pub := conns[room*perRoom]
			for s := 0; s < msgsPerRoom; s++ {
				payload, _ := json.Marshal(map[string]any{"type": "chat", "room": room, "seq": s, "ns": time.Now().UnixNano()})
				_ = wsWriteFrame(pub.conn, 0x01, payload)
				time.Sleep(50 * time.Millisecond)
			}
		}(r)
	}
	pwg.Wait()
	rwg.Wait()
	elapsed := time.Since(start).Seconds()
	for _, c := range conns {
		if c.conn != nil {
			c.conn.Close()
		}
	}
	var allLat []float64
	for _, xs := range lat {
		allLat = append(allLat, xs...)
	}
	expected := int64(rooms * perRoom * msgsPerRoom)
	p99 := percentile(allLat, 0.99)
	return map[string]any{
		"case":              "APP03",
		"elapsed_seconds":   elapsed,
		"operations":        expected,
		"valid_operations":  delivered.Load(),
		"failed_operations": (expected - delivered.Load()) + dupOrLeak.Load(),
		"primary_value":     p99,
		"p50_ms":            percentile(allLat, 0.50),
		"p95_ms":            percentile(allLat, 0.95),
		"p99_ms":            p99,
		"valid":             delivered.Load() == expected && dupOrLeak.Load() == 0,
	}
}

func runM05Idle(proto, addr, baseURL string, count int, holdSeconds float64) map[string]any {
	if proto == "ws" {
		conns := make([]net.Conn, count)
		brs := make([]*bufio.Reader, count)
		var fails atomic.Int64
		var wg sync.WaitGroup
		sem := make(chan struct{}, 64)
		for i := 0; i < count; i++ {
			wg.Add(1)
			go func(idx int) {
				defer wg.Done()
				sem <- struct{}{}
				defer func() { <-sem }()
				c, br, err := wsHandshake(addr, "/ws")
				if err != nil {
					fails.Add(1)
					return
				}
				conns[idx] = c
				brs[idx] = br
			}(i)
		}
		wg.Wait()
		if fails.Load() > 0 {
			for _, c := range conns {
				if c != nil {
					c.Close()
				}
			}
			return map[string]any{"case": "M05", "valid": false, "failed_operations": fails.Load()}
		}
		fmt.Println("IDLE_ESTABLISHED")
		_ = os.Stdout.Sync()
		time.Sleep(time.Duration(holdSeconds * float64(time.Second)))
		// Verify sample health after hold
		var unhealthy int64
		for i := 0; i < count; i += 25 {
			_ = conns[i].SetDeadline(time.Now().Add(2 * time.Second))
			if err := wsWriteFrame(conns[i], 0x01, []byte("ping")); err != nil {
				unhealthy++
				continue
			}
			if _, resp, err := wsReadFrame(brs[i]); err != nil || string(resp) != "ping" {
				unhealthy++
			}
		}
		for _, c := range conns {
			if c != nil {
				c.Close()
			}
		}
		return map[string]any{"case": "M05", "operations": count, "valid": unhealthy == 0, "failed_operations": unhealthy}
	}

	// HTTP 1000 persistent idle TCP connections with HTTP/1.1 keep-alive
	conns := make([]net.Conn, count)
	brs := make([]*bufio.Reader, count)
	var fails atomic.Int64
	var wg sync.WaitGroup
	sem := make(chan struct{}, 64)
	for i := 0; i < count; i++ {
		wg.Add(1)
		go func(idx int) {
			defer wg.Done()
			sem <- struct{}{}
			defer func() { <-sem }()
			c, err := net.DialTimeout("tcp", addr, 5*time.Second)
			if err != nil {
				fails.Add(1)
				return
			}
			br := bufio.NewReader(c)
			_, err = c.Write([]byte("GET /plain HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n"))
			if err != nil {
				c.Close()
				fails.Add(1)
				return
			}
			resp, rerr := http.ReadResponse(br, nil)
			if rerr != nil || resp.StatusCode != 200 {
				c.Close()
				fails.Add(1)
				return
			}
			_, _ = io.ReadAll(resp.Body)
			resp.Body.Close()
			conns[idx] = c
			brs[idx] = br
		}(i)
	}
	wg.Wait()
	if fails.Load() > 0 {
		for _, c := range conns {
			if c != nil {
				c.Close()
			}
		}
		return map[string]any{"case": "M05", "valid": false, "failed_operations": fails.Load()}
	}
	fmt.Println("IDLE_ESTABLISHED")
	_ = os.Stdout.Sync()
	time.Sleep(time.Duration(holdSeconds * float64(time.Second)))
	var unhealthy int64
	for i := 0; i < count; i += 25 {
		_ = conns[i].SetDeadline(time.Now().Add(2 * time.Second))
		if _, err := conns[i].Write([]byte("GET /plain HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n")); err != nil {
			unhealthy++
			continue
		}
		resp, err := http.ReadResponse(brs[i], nil)
		if err != nil || resp.StatusCode != 200 {
			unhealthy++
			continue
		}
		_, _ = io.ReadAll(resp.Body)
		resp.Body.Close()
	}
	for _, c := range conns {
		if c != nil {
			c.Close()
		}
	}
	_ = baseURL
	return map[string]any{"case": "M05", "operations": count, "valid": unhealthy == 0, "failed_operations": unhealthy}
}

func main() {
	caseID := flag.String("case", "", "S06|S07|S09_PERSIST|S09_NEW|S10|S11_RATE|S12|W02|W03|APP03|M05_HTTP|M05_WS|M04_RATE")
	baseURL := flag.String("url", "http://127.0.0.1:32000", "base URL")
	addr := flag.String("addr", "127.0.0.1:32000", "host:port")
	conc := flag.Int("concurrency", 16, "concurrency or connections")
	streams := flag.Int("streams", 10, "H2 streams per connection")
	seconds := flag.Float64("duration", 10, "duration seconds")
	rate := flag.Float64("rate", 200, "target req/s")
	lowRate := flag.Float64("low-rate", 50, "recovery req/s")
	caPath := flag.String("ca", "", "CA PEM path")
	flag.Parse()

	var out map[string]any
	switch *caseID {
	case "S06":
		out = runS06(*baseURL, *conc)
	case "S07":
		out = runS07(*baseURL, *conc)
	case "S09_PERSIST":
		out = runHTTPClosedLoop("S09", *baseURL, *conc, *seconds, *caPath, false, false)
	case "S09_NEW":
		out = runHTTPClosedLoop("S09", *baseURL, *conc, *seconds, *caPath, true, false)
	case "S10":
		out = runHTTPClosedLoop("S10", *baseURL, *conc*(*streams), *seconds, *caPath, false, true)
	case "S11_RATE":
		out = runRateLoad("S11", *baseURL, *rate, *seconds, *conc)
	case "M04_RATE":
		out = runRateLoad("M04", *baseURL, *rate, *seconds, *conc)
	case "S12":
		out = runS12Overload(*baseURL, *rate, *lowRate)
	case "W02":
		out = runW02(*addr, 10, 100, *seconds)
	case "W03":
		out = runW03(*addr, *rate, *seconds)
	case "APP03":
		out = runAPP03(*addr)
	case "M05_HTTP":
		out = runM05Idle("http", *addr, *baseURL, *conc, *seconds)
	case "M05_WS":
		out = runM05Idle("ws", *addr, *baseURL, *conc, *seconds)
	default:
		panic("unknown case: " + *caseID)
	}
	out["go_version"] = runtime.Version()
	_ = json.NewEncoder(os.Stdout).Encode(out)
}
