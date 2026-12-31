// Package bridge connects a browser to a Slipstream host.
//
// Browsers can't open plain QUIC connections, so a server has to carry the
// host's streams over a websocket. The browser speaks the protocol itself, with
// the client in the web folder of the Slipstream repository: this package only
// logs in, so that the credentials stay on the server, and passes everything
// else on unread.
//
//	conn, err := bridge.Dial(ctx, bridge.Target{Addr: "myserver:47800", ...})
//	if err != nil {
//		ws.Close(bridge.CloseStatus(err))
//		return
//	}
//	conn.Serve(ctx, ws)
package bridge

import (
	"encoding/binary"
	"errors"
	"fmt"
	"io"
)

// ProtocolVersion is the version of Slipstream's protocol spoken here. The
// browser is told it, and refuses to go on if it knows another. The same number
// is PROTOCOL_VERSION in web/src/protocol.ts and crates/proto/src/lib.rs.
const ProtocolVersion = 11

// versionALPN is offered by every version. The two sides only settle on it if
// they have no version in common, and then the host says which one it has.
const versionALPN = "slip-version"

func alpn() string { return fmt.Sprintf("slip/%d", ProtocolVersion) }

// maxMessage is the largest message either side accepts.
const maxMessage = 4 << 20

// Variants of ServerMsg that matter while logging in, in the order they are
// declared in slip-proto.
const (
	msgWelcome  = 0
	msgRejected = 1
	msgWait     = 2
	msgHandoff  = 3
)

// hello is what a client starts with. Values are encoded as postcard does:
// integers as LEB128, texts and lists with their length in front.
type hello struct {
	machine, user, password string
	// token takes the place of the user and password: the secret part of a
	// pairing key, or what a handoff gave.
	token []byte
}

func (h hello) encode() []byte {
	b := binary.AppendUvarint(nil, ProtocolVersion)
	b = appendString(b, h.machine)
	if h.token != nil {
		b = append(b, 0) // Auth::Token
		b = append(b, h.token...)
	} else {
		b = append(b, 1) // Auth::Password
		b = appendString(b, h.user)
		b = appendString(b, h.password)
	}
	b = append(b, 1, 0) // one codec: H.264
	// Settings until the browser sends its own.
	b = binary.AppendUvarint(b, 60) // frames per second
	b = append(b, 75)               // quality
	b = binary.AppendUvarint(b, 0)  // bandwidth: up to the host
	b = append(b, 1, 0)             // exact pixels, no sound
	b = append(b, 0)                // optimized for the frame rate
	b = append(b, 2)                // the desktop keeps its size
	return append(b, 0)             // no screens: keep the size there is
}

func appendString(b []byte, s string) []byte {
	return append(binary.AppendUvarint(b, uint64(len(s))), s...)
}

// frameMessage puts a message's length in front of it.
func frameMessage(body []byte) []byte {
	return append(binary.LittleEndian.AppendUint32(make([]byte, 0, 4+len(body)), uint32(len(body))), body...)
}

// readMessage reads one message, without its length.
func readMessage(r io.Reader) ([]byte, error) {
	var head [4]byte
	if _, err := io.ReadFull(r, head[:]); err != nil {
		return nil, err
	}
	n := binary.LittleEndian.Uint32(head[:])
	if n > maxMessage {
		return nil, fmt.Errorf("bridge: oversized message (%d bytes)", n)
	}
	body := make([]byte, n)
	_, err := io.ReadFull(r, body)
	return body, err
}

var errMalformed = errors.New("bridge: malformed message")

func takeUvarint(b []byte) (uint64, []byte, error) {
	v, n := binary.Uvarint(b)
	if n <= 0 {
		return 0, nil, errMalformed
	}
	return v, b[n:], nil
}

func takeString(b []byte) (string, []byte, error) {
	n, b, err := takeUvarint(b)
	if err != nil || n > uint64(len(b)) {
		return "", nil, errMalformed
	}
	return string(b[:n]), b[n:], nil
}
