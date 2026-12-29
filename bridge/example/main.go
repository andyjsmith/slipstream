// Example shows a Slipstream host's desktop in the browser:
//
//	cd web && npm ci && npm run build && cd ../bridge
//	SLIP_KEY=$(ssh myserver sudo slip-host --show-key) go run ./example -host myserver
//
// A host that several people use wants an account as well: add -user NAME, and
// set SLIP_PASSWORD. Then open http://localhost:8080. It has no login of its own and only listens
// on this computer: a real server has to check who may connect.
package main

import (
	"context"
	_ "embed"
	"flag"
	"log"
	"net"
	"net/http"
	"os"
	"time"

	"github.com/andyjsmith/slipstream/bridge"
	"github.com/coder/websocket"
)

//go:embed index.html
var page []byte

func main() {
	host := flag.String("host", "", "the host, with a port if it isn't "+bridge.DefaultPort)
	machine := flag.String("machine", "", "a virtual machine on the host")
	user := flag.String("user", "", "an account on the host, whose password is in SLIP_PASSWORD")
	listen := flag.String("listen", "localhost:8080", "where to serve the page")
	client := flag.String("client", "../web/dist", "the folder with the built client")
	flag.Parse()

	fingerprint, token, err := bridge.ParseKey(os.Getenv("SLIP_KEY"))
	if err != nil {
		log.Fatal("SLIP_KEY: ", err)
	}
	target := bridge.Target{Addr: *host, Fingerprint: fingerprint, Machine: *machine, Token: token}
	if *user != "" {
		target.User, target.Password, target.Token = *user, os.Getenv("SLIP_PASSWORD"), nil
	}
	if _, _, err := net.SplitHostPort(*host); err != nil {
		target.Addr = net.JoinHostPort(*host, bridge.DefaultPort)
	}

	http.HandleFunc("GET /{$}", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.Write(page)
	})
	http.Handle("GET /client/", http.StripPrefix("/client/", http.FileServer(http.Dir(*client))))
	http.HandleFunc("GET /desktop", func(w http.ResponseWriter, r *http.Request) {
		// Accept refuses pages of other sites.
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		ctx, cancel := context.WithTimeout(r.Context(), 20*time.Second)
		conn, err := bridge.Dial(ctx, target)
		cancel()
		if err != nil {
			log.Print(err)
			ws.Close(bridge.CloseStatus(err))
			return
		}
		conn.Serve(r.Context(), ws)
	})
	log.Printf("http://%s", *listen)
	log.Fatal(http.ListenAndServe(*listen, nil))
}
