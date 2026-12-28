package bridge

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"math/big"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/quic-go/quic-go"
)

// vector returns a message encoded by Slipstream itself, with its length.
func vector(t *testing.T, name string) []byte {
	t.Helper()
	raw, err := os.ReadFile("testdata/vectors.json")
	if err != nil {
		t.Fatal(err)
	}
	var all map[string]string
	if err := json.Unmarshal(raw, &all); err != nil {
		t.Fatal(err)
	}
	b, err := hex.DecodeString(all[name])
	if err != nil || len(b) == 0 {
		t.Fatalf("vector %s: %v", name, err)
	}
	return b
}

func TestHelloMatchesSlipstream(t *testing.T) {
	got := frameMessage(hello{machine: "231", user: "ann@pve!quicksand", password: "s3cret"}.encode())
	if want := vector(t, "hello"); !bytes.Equal(got, want) {
		t.Fatalf("got  %x\nwant %x", got, want)
	}
}

func TestPairingKeys(t *testing.T) {
	fp, token, err := ParseKey(strings.Repeat("01", 32) + strings.Repeat("ab", 32) + "\n")
	if err != nil || fp[0] != 0xab || !bytes.Equal(token, bytes.Repeat([]byte{1}, 32)) {
		t.Errorf("got %x, %x, %v", fp, token, err)
	}
	for _, bad := range []string{"", "abcd", strings.Repeat("x", 128)} {
		if _, _, err := ParseKey(bad); err == nil {
			t.Errorf("%q was accepted", bad)
		}
	}
}

func selfSigned(t *testing.T) tls.Certificate {
	t.Helper()
	pub, key, _ := ed25519.GenerateKey(rand.Reader)
	tmpl := &x509.Certificate{SerialNumber: big.NewInt(1), NotAfter: time.Now().Add(time.Hour)}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, tmpl, pub, key)
	if err != nil {
		t.Fatal(err)
	}
	return tls.Certificate{Certificate: [][]byte{der}, PrivateKey: key}
}

// host runs a Slipstream host that answers each connection with serve.
func host(t *testing.T, protos []string, serve func(*quic.Conn)) Target {
	t.Helper()
	cert := selfSigned(t)
	l, err := quic.ListenAddr("127.0.0.1:0", &tls.Config{
		Certificates: []tls.Certificate{cert},
		NextProtos:   protos,
	}, &quic.Config{EnableDatagrams: true})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { l.Close() })
	go func() {
		for {
			c, err := l.Accept(context.Background())
			if err != nil {
				return
			}
			go serve(c)
		}
	}()
	return Target{Addr: l.Addr().String(), Fingerprint: sha256.Sum256(cert.Certificate[0]), Machine: "231", User: "ann@pve!quicksand", Password: "s3cret"}
}

// welcome logs a client in and returns the control stream.
func welcome(t *testing.T, c *quic.Conn) *quic.Stream {
	s, err := c.AcceptStream(context.Background())
	if err != nil {
		return nil
	}
	got, err := readMessage(s)
	if want := vector(t, "hello")[4:]; err != nil || !bytes.Equal(got, want) {
		t.Errorf("hello: got %x, %v", got, err)
	}
	s.Write(vector(t, "wait"))
	s.Write(vector(t, "welcome"))
	return s
}

func testContext(t *testing.T) context.Context {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	t.Cleanup(cancel)
	return ctx
}

// The host answers a login for a machine by sending the client on: the same
// address then shows another certificate, and takes a token.
func TestHandoff(t *testing.T) {
	first, second := selfSigned(t), selfSigned(t)
	token := bytes.Repeat([]byte{7}, 32)
	var current atomic.Pointer[tls.Certificate]
	current.Store(&first)
	from := make(chan string, 2)
	var visits atomic.Int32
	l, err := quic.ListenAddr("127.0.0.1:0", &tls.Config{
		GetCertificate: func(*tls.ClientHelloInfo) (*tls.Certificate, error) { return current.Load(), nil },
		NextProtos:     []string{alpn()},
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	go func() {
		for {
			c, err := l.Accept(context.Background())
			if err != nil {
				return
			}
			s, err := c.AcceptStream(context.Background())
			if err != nil {
				continue // the client saw the wrong certificate
			}
			n := visits.Add(1) - 1
			from <- c.RemoteAddr().String()
			got, _ := readMessage(s)
			if n == 0 {
				fp := sha256.Sum256(second.Certificate[0])
				s.Write(frameMessage(append(append([]byte{msgHandoff}, token...), fp[:]...)))
				time.AfterFunc(100*time.Millisecond, func() { current.Store(&second) })
				continue
			}
			if !bytes.Equal(got, hello{machine: "231", token: token}.encode()) {
				t.Errorf("second hello: %x", got)
			}
			s.Write(vector(t, "welcome"))
		}
	}()
	c, err := Dial(testContext(t), Target{Addr: l.Addr().String(), Fingerprint: sha256.Sum256(first.Certificate[0]), Machine: "231", User: "u", Password: "p"})
	if err != nil {
		t.Fatal(err)
	}
	c.Close()
	if a, b := <-from, <-from; a != b {
		t.Errorf("came back from %s instead of %s", b, a)
	}
}

func TestDialRefusals(t *testing.T) {
	var logins atomic.Int32
	reject := func(c *quic.Conn) {
		s, err := c.AcceptStream(context.Background())
		if err != nil {
			return
		}
		logins.Add(1)
		readMessage(s)
		s.Write(vector(t, "rejected"))
	}
	good := []string{alpn(), versionALPN}
	imposter := host(t, good, reject)
	imposter.Fingerprint[0] ^= 1

	for _, tc := range []struct {
		name   string
		target Target
		want   string
		code   websocket.StatusCode
	}{
		{"rejected", host(t, good, reject), "Wrong user name or password.", 4001},
		{"certificate", imposter, "certificate isn't the expected one", 4001},
		{"other version", host(t, []string{"slip/10", versionALPN}, func(c *quic.Conn) { c.CloseWithError(closeVersion, "10 1.2.3") }), "protocol version 10 (Slipstream 1.2.3)", 4006},
		{"version from before versions were told", host(t, []string{"slip/5"}, func(*quic.Conn) {}), "another protocol version", 4006},
	} {
		t.Run(tc.name, func(t *testing.T) {
			logins.Store(0)
			_, err := Dial(testContext(t), tc.target)
			if err == nil || !strings.Contains(err.Error(), tc.want) {
				t.Fatalf("got %v, want %q", err, tc.want)
			}
			if code, _ := CloseStatus(err); code != tc.code {
				t.Errorf("close code %d, want %d", code, tc.code)
			}
			if tc.name == "certificate" && logins.Load() != 0 {
				t.Error("the login was sent to a host with the wrong certificate")
			}
		})
	}
}

// browse serves a connection to target over a websocket, and returns the
// browser's end.
func browse(t *testing.T, target Target) *websocket.Conn {
	t.Helper()
	conn, err := Dial(testContext(t), target)
	if err != nil {
		t.Fatal(err)
	}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			t.Error(err)
			return
		}
		conn.Serve(r.Context(), ws)
	}))
	t.Cleanup(srv.Close)
	ws, _, err := websocket.Dial(testContext(t), srv.URL, nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ws.CloseNow() })
	ws.SetReadLimit(-1)
	return ws
}

func TestServe(t *testing.T) {
	picture := make([]byte, 3*chunkSize+17)
	rand.Read(picture)
	received := make(chan []byte, 1)
	ws := browse(t, host(t, []string{alpn()}, func(c *quic.Conn) {
		control := welcome(t, c)
		control.Write(vector(t, "clipboard"))
		p, _ := c.OpenUniStream()
		p.Write(picture)
		p.Close()
		in, err := c.AcceptUniStream(context.Background())
		if err != nil {
			return
		}
		msg := make([]byte, len(vector(t, "key")))
		io.ReadFull(in, msg)
		received <- msg
		c.CloseWithError(2, "another viewer connected")
	}))
	ctx := testContext(t)

	var control [][]byte
	var got []byte
	for done := false; !done || len(control) < 3; {
		_, msg, err := ws.Read(ctx)
		if err != nil {
			t.Fatal(err)
		}
		if msg[0] != toBrowserPicture {
			control = append(control, msg)
			continue
		}
		got = append(got, msg[pictureHeader:]...)
		done = msg[5] == pictureEnd
	}
	if string(control[0]) != "\x00"+`{"protocol":9}` || !bytes.Equal(control[1][1:], vector(t, "welcome")[4:]) || !bytes.Equal(control[2][1:], vector(t, "clipboard")[4:]) {
		t.Errorf("control messages: %q", control)
	}
	if !bytes.Equal(got, picture) {
		t.Error("the picture arrived damaged")
	}

	ws.Write(ctx, websocket.MessageBinary, append([]byte{0}, vector(t, "key")...))
	if msg := <-received; !bytes.Equal(msg, vector(t, "key")) {
		t.Errorf("input arrived as %x", msg)
	}
	_, _, err := ws.Read(ctx)
	var ce websocket.CloseError
	if !errors.As(err, &ce) || ce.Code != 4002 || ce.Reason != "another viewer connected" {
		t.Errorf("closed with %v", err)
	}
}

func TestServeSound(t *testing.T) {
	ws := browse(t, host(t, []string{alpn()}, func(c *quic.Conn) {
		welcome(t, c)
		for range 3 {
			c.SendDatagram([]byte("sound"))
		}
	}))
	for sounds := 0; sounds < 3; {
		_, msg, err := ws.Read(testContext(t))
		if err != nil {
			t.Fatal(err)
		}
		if msg[0] != toBrowserSound {
			continue
		}
		if sounds++; string(msg[1:]) != "sound" {
			t.Errorf("sound arrived as %q", msg)
		}
	}
}

func TestServeRejectsMalformedInput(t *testing.T) {
	for _, bad := range [][]byte{{}, {0, 1, 0, 0, 0}, {7, 1, 0, 0, 0, 4}, {0, 9, 0, 0, 0, 4}} {
		ws := browse(t, host(t, []string{alpn()}, func(c *quic.Conn) { welcome(t, c) }))
		ws.Write(testContext(t), websocket.MessageBinary, bad)
		for {
			_, _, err := ws.Read(testContext(t))
			if err == nil {
				continue
			}
			if websocket.CloseStatus(err) != websocket.StatusPolicyViolation {
				t.Errorf("%x: closed with %v", bad, err)
			}
			break
		}
	}
}

// A browser that stops reading must stop the host, not fill the server's
// memory.
func TestServeHoldsBackTheHost(t *testing.T) {
	var sent atomic.Int64
	stalled := make(chan struct{})
	browse(t, host(t, []string{alpn()}, func(c *quic.Conn) {
		welcome(t, c)
		block := make([]byte, 256<<10)
		binary.LittleEndian.PutUint32(block, 1)
		go func() {
			for last := int64(-1); last != sent.Load(); time.Sleep(time.Second) {
				last = sent.Load()
			}
			close(stalled)
		}()
		for {
			p, err := c.OpenUniStreamSync(context.Background())
			if err != nil {
				return
			}
			go func() {
				for range 16 {
					n, err := p.Write(block)
					sent.Add(int64(n))
					if err != nil {
						return
					}
				}
				p.Close()
			}()
			time.Sleep(time.Millisecond)
		}
	}))
	select {
	case <-stalled:
	case <-time.After(20 * time.Second):
		t.Fatal("the host was never held back")
	}
	if n := sent.Load(); n > 64<<20 {
		t.Errorf("%d MiB were taken for a browser that reads nothing", n>>20)
	} else {
		t.Logf("held back after %d MiB", n>>20)
	}
}
