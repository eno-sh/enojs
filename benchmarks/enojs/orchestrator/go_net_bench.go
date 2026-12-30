package main

import (
	"bufio"
	"bytes"
	"crypto/rand"
	"crypto/sha1"
	"encoding/base64"
	"encoding/binary"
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

func runFixtureServer(addr string) {
	mux := http.NewServeMux()
	mux.HandleFunc("/json", func(w http.ResponseWriter, r *http.Request) {
		id := r.URL.Query().Get("id")
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(map[string]string{"id": id, "message": "hello"})
	})
	mux.HandleFunc("/slow", func(w http.ResponseWriter, r *http.Request) {
		msStr := r.URL.Query().Get("ms")
		ms, _ := strconv.Atoi(msStr)
		if ms < 0 || ms > 5000 {
			ms = 200
		}
		select {
		case <-time.After(time.Duration(ms) * time.Millisecond):
			w.Header().Set("Content-Type", "application/json")
			_, _ = w.Write([]byte(`{"ok":true}`))
		case <-r.Context().Done():
			return
		}
	})
	mux.HandleFunc("/downstream", func(w http.ResponseWriter, r *http.Request) {
		seq, _ := strconv.Atoi(r.URL.Query().Get("seq"))
		if seq%20 == 0 {
			w.WriteHeader(http.StatusServiceUnavailable)
			_, _ = w.Write([]byte(`{"error":"simulated 503"}`))
			return
		}
		w.Header().Set("Content-Type", "application/json")
		fmt.Fprintf(w, `{"ok":true,"seq":%d}`, seq)
	})
	payload16m := make([]byte, 16*1024*1024)
	for i := range payload16m {
		payload16m[i] = byte((i*31 + 7) & 255)
	}
	mux.HandleFunc("/stream16m", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/octet-stream")
		w.Header().Set("Content-Length", strconv.Itoa(len(payload16m)))
		for off := 0; off < len(payload16m); off += 65536 {
			end := off + 65536
			if end > len(payload16m) {
				end = len(payload16m)
			}
			if _, err := w.Write(payload16m[off:end]); err != nil {
				return
			}
		}
	})

	ln, err := net.Listen("tcp", addr)
	if err != nil {
		panic(err)
	}
	_, port, _ := net.SplitHostPort(ln.Addr().String())
	fmt.Printf("READY %s\n", port)
	_ = os.Stdout.Sync()
	srv := &http.Server{Handler: mux}
	if err := srv.Serve(ln); err != nil {
		panic(err)
	}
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
	br := bufio.NewReader(conn)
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

func runWsLoad(addr string, path string, clients int, ratePerClient float64, seconds float64) {
	cpu0 := cpuSeconds()
	start := time.Now()
	interval := time.Duration(float64(time.Second) / ratePerClient)
	msgsPerClient := int(math.Round(seconds * ratePerClient))
	var valid, failed atomic.Int64
	var errMu sync.Mutex
	errs := make([]string, 0, 20)
	allLat := make([][]float64, clients)
	var wg sync.WaitGroup
	gate := make(chan struct{})

	for w := 0; w < clients; w++ {
		wg.Add(1)
		go func(worker int) {
			defer wg.Done()
			conn, br, err := wsHandshake(addr, path)
			if err != nil {
				failed.Add(int64(msgsPerClient))
				errMu.Lock()
				if len(errs) < 20 {
					errs = append(errs, err.Error())
				}
				errMu.Unlock()
				return
			}
			defer conn.Close()
			<-gate
			local := make([]float64, 0, msgsPerClient)
			payload := make([]byte, 256)
			for i := 24; i < 256; i++ {
				payload[i] = byte((worker + i) & 255)
			}
			ticker := time.NewTicker(interval)
			defer ticker.Stop()
			for seq := 0; seq < msgsPerClient; seq++ {
				if seq > 0 {
					<-ticker.C
				}
				binary.BigEndian.PutUint64(payload[0:8], uint64(worker))
				binary.BigEndian.PutUint64(payload[8:16], uint64(seq))
				t0 := time.Now()
				binary.BigEndian.PutUint64(payload[16:24], uint64(t0.UnixNano()))
				_ = conn.SetDeadline(time.Now().Add(5 * time.Second))
				if err := wsWriteFrame(conn, 0x02, payload); err != nil {
					failed.Add(1)
					errMu.Lock()
					if len(errs) < 20 {
						errs = append(errs, err.Error())
					}
					errMu.Unlock()
					continue
				}
				for {
					op, resp, err := wsReadFrame(br)
					if err != nil {
						failed.Add(1)
						errMu.Lock()
						if len(errs) < 20 {
							errs = append(errs, err.Error())
						}
						errMu.Unlock()
						break
					}
					if op == 0x09 {
						_ = wsWriteFrame(conn, 0x0a, resp)
						continue
					}
					rtt := float64(time.Since(t0).Nanoseconds()) / 1e6
					local = append(local, rtt)
					if bytes.Equal(resp, payload) {
						valid.Add(1)
					} else {
						failed.Add(1)
						errMu.Lock()
						if len(errs) < 20 {
							errs = append(errs, "ws echo payload mismatch")
						}
						errMu.Unlock()
					}
					break
				}
			}
			_ = wsWriteFrame(conn, 0x08, nil)
			allLat[worker] = local
		}(w)
	}
	close(gate)
	wg.Wait()
	elapsed := time.Since(start).Seconds()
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
	out := map[string]any{
		"case":                         "W01",
		"clients":                      clients,
		"elapsed_seconds":              elapsed,
		"operations":                   n,
		"valid_operations":             valid.Load(),
		"failed_operations":            failed.Load(),
		"primary_value":                percentile(lat, 0.99),
		"p50_ms":                       percentile(lat, 0.50),
		"p95_ms":                       percentile(lat, 0.95),
		"p99_ms":                       percentile(lat, 0.99),
		"max_ms":                       percentile(lat, 1.0),
		"error_percent":                errPct,
		"client_cpu_seconds":           cpu,
		"client_cpu_percent_of_4_cores": 100 * cpu / (elapsed * 4),
		"go_version":                   runtime.Version(),
		"errors":                       errs,
		"valid":                        valid.Load() == int64(clients*msgsPerClient) && failed.Load() == 0,
	}
	_ = json.NewEncoder(os.Stdout).Encode(out)
}

func runTCPEchoLoad(addr string, conns int, seconds float64) {
	cpu0 := cpuSeconds()
	start := time.Now()
	deadline := start.Add(time.Duration(seconds * float64(time.Second)))
	var valid, failed atomic.Int64
	var wg sync.WaitGroup
	gate := make(chan struct{})
	for w := 0; w < conns; w++ {
		wg.Add(1)
		go func(worker int) {
			defer wg.Done()
			c, err := net.DialTimeout("tcp", addr, 5*time.Second)
			if err != nil {
				failed.Add(1)
				return
			}
			defer c.Close()
			<-gate
			frame := make([]byte, 4+4096)
			binary.BigEndian.PutUint32(frame[0:4], 4096)
			for i := 12; i < len(frame); i++ {
				frame[i] = byte((worker*7 + i) & 255)
			}
			resp := make([]byte, 4+4096)
			for seq := 0; time.Now().Before(deadline); seq++ {
				binary.BigEndian.PutUint32(frame[4:8], uint32(worker))
				binary.BigEndian.PutUint32(frame[8:12], uint32(seq))
				_ = c.SetDeadline(time.Now().Add(5 * time.Second))
				if _, err := c.Write(frame); err != nil {
					failed.Add(1)
					return
				}
				if _, err := io.ReadFull(c, resp); err != nil {
					failed.Add(1)
					return
				}
				if bytes.Equal(resp, frame) {
					valid.Add(1)
				} else {
					failed.Add(1)
				}
			}
		}(w)
	}
	close(gate)
	wg.Wait()
	elapsed := time.Since(start).Seconds()
	cpu := cpuSeconds() - cpu0
	n := valid.Load() + failed.Load()
	_ = json.NewEncoder(os.Stdout).Encode(map[string]any{
		"case":                         "N03",
		"concurrency":                  conns,
		"elapsed_seconds":              elapsed,
		"operations":                   n,
		"valid_operations":             valid.Load(),
		"failed_operations":            failed.Load(),
		"primary_value":                float64(valid.Load()) / elapsed,
		"client_cpu_seconds":           cpu,
		"client_cpu_percent_of_4_cores": 100 * cpu / (elapsed * 4),
		"valid":                        n > 0 && failed.Load() == 0,
	})
}

func runUDPLoad(addr string, pps int, seconds float64) {
	cpu0 := cpuSeconds()
	conn, err := net.Dial("udp", addr)
	if err != nil {
		panic(err)
	}
	defer conn.Close()
	total := int(math.Round(float64(pps) * seconds))
	sentTimes := make([]time.Time, total)
	lat := make([]float64, 0, total)
	var valid, lost, reordered int64
	var mu sync.Mutex
	doneRecv := make(chan struct{})
	expectedSeq := uint64(0)

	go func() {
		defer close(doneRecv)
		buf := make([]byte, 512)
		for {
			_ = conn.SetReadDeadline(time.Now().Add(500 * time.Millisecond))
			n, err := conn.Read(buf)
			if err != nil {
				return
			}
			if n != 256 {
				continue
			}
			seq := binary.BigEndian.Uint64(buf[0:8])
			if int(seq) >= total {
				continue
			}
			if seq < expectedSeq {
				reordered++
			} else {
				expectedSeq = seq + 1
			}
			rtt := float64(time.Since(sentTimes[seq]).Nanoseconds()) / 1e6
			mu.Lock()
			lat = append(lat, rtt)
			valid++
			mu.Unlock()
		}
	}()

	interval := time.Second / time.Duration(pps)
	start := time.Now()
	pkt := make([]byte, 256)
	for i := 8; i < 256; i++ {
		pkt[i] = byte(i)
	}
	for seq := 0; seq < total; seq++ {
		target := start.Add(time.Duration(seq) * interval)
		if d := time.Until(target); d > 0 {
			time.Sleep(d)
		}
		binary.BigEndian.PutUint64(pkt[0:8], uint64(seq))
		sentTimes[seq] = time.Now()
		if _, err := conn.Write(pkt); err != nil {
			lost++
		}
	}
	<-doneRecv
	elapsed := time.Since(start).Seconds()
	cpu := cpuSeconds() - cpu0
	lost = int64(total) - valid
	lossPct := 100.0 * float64(lost) / float64(total)
	_ = json.NewEncoder(os.Stdout).Encode(map[string]any{
		"case":                         "N04",
		"pps":                          pps,
		"elapsed_seconds":              elapsed,
		"operations":                   total,
		"valid_operations":             valid,
		"failed_operations":            lost,
		"loss_percent":                 lossPct,
		"reordered":                    reordered,
		"primary_value":                percentile(lat, 0.99),
		"p50_ms":                       percentile(lat, 0.50),
		"p95_ms":                       percentile(lat, 0.95),
		"p99_ms":                       percentile(lat, 0.99),
		"client_cpu_seconds":           cpu,
		"client_cpu_percent_of_4_cores": 100 * cpu / (elapsed * 4),
		"valid":                        lossPct <= 0.1 && valid > 0,
	})
}

func main() {
	mode := flag.String("mode", "fixture-server", "fixture-server|ws-load|tcp-echo|udp-load")
	addr := flag.String("addr", "127.0.0.1:0", "listen or target host:port")
	path := flag.String("path", "/ws", "ws path")
	clients := flag.Int("clients", 100, "client concurrency")
	rate := flag.Float64("rate", 10, "messages per second per client")
	pps := flag.Int("pps", 5000, "udp packets per second")
	seconds := flag.Float64("duration", 10, "measurement duration seconds")
	flag.Parse()

	switch *mode {
	case "fixture-server":
		runFixtureServer(*addr)
	case "ws-load":
		runWsLoad(*addr, *path, *clients, *rate, *seconds)
	case "tcp-echo":
		runTCPEchoLoad(*addr, *clients, *seconds)
	case "udp-load":
		runUDPLoad(*addr, *pps, *seconds)
	default:
		panic("unknown mode: " + *mode)
	}
}
