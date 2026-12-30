package bridge

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"sync"
	"unicode/utf8"

	"github.com/coder/websocket"
	"github.com/quic-go/quic-go"
)

// What goes over the websocket, all as binary messages.
//
// To the browser, the first byte says what follows:
//
//	0  JSON about this end: {"protocol": 10, "streams": true}. Always the first
//	   message.
//	1  A ServerMsg.
//	2  Part of a picture's stream: a 32-bit little-endian number that tells
//	   streams apart, a byte with flags, and the bytes that come next.
//	3  A packet of sound, as the host sent it.
//	4  Part of a stream with files or images. See streams.go.
//
// From the browser, the first byte is the stream to put the rest on: 0 for
// input, 1 for feedback. The rest is one ClientMsg with its length in front.
// With 2, it is part of a stream with files or images.
//
// Closing codes are the host's own plus 4000.
const (
	toBrowserAbout   = 0
	toBrowserMessage = 1
	toBrowserPicture = 2
	toBrowserSound   = 3
	toBrowserStream  = 4

	pictureEnd     = 1 // the stream is complete
	pictureAborted = 2 // the rest of the stream will never come

	fromBrowserStreams = 2 // for input and feedback
	fromBrowserStream  = 2

	closeCodeBase = 4000
)

// chunkSize is how much of a picture goes into one websocket message, so that
// a large picture doesn't hold up the small ones behind it.
const chunkSize = 64 << 10

const pictureHeader = 6

var chunks = sync.Pool{New: func() any { b := make([]byte, pictureHeader+chunkSize); return &b }}

// Serve carries the connection's streams over ws until either side ends, and
// closes both.
//
// Nothing piles up here: a stream is only read once the bytes before it have
// been handed to the websocket, so a slow browser fills the QUIC windows and
// the host stops. The browser's Acks keep it from getting that far.
func (c *Conn) Serve(ctx context.Context, ws *websocket.Conn) {
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	ws.SetReadLimit(maxMessage + 5)

	both := &streams{ctx: ctx, conn: c, ws: ws, open: map[uint32]*stream{}}
	errs := make(chan error, 3)
	go func() { errs <- c.sendControl(ctx, ws) }()
	go func() { errs <- c.sendPictures(ctx, ws) }()
	go c.sendSound(ctx, ws)
	go both.accept()
	go func() { errs <- c.receive(ctx, ws, both) }()
	err := <-errs

	code, reason := c.whyClosed(err)
	// The host first: closing the websocket waits for the browser's answer.
	c.Close()
	ws.Close(code, reason)
}

func (c *Conn) sendControl(ctx context.Context, ws *websocket.Conn) error {
	about, err := json.Marshal(map[string]any{"protocol": ProtocolVersion, "streams": true})
	if err != nil {
		return err
	}
	if err := ws.Write(ctx, websocket.MessageBinary, append([]byte{toBrowserAbout}, about...)); err != nil {
		return err
	}
	for msg := c.welcome; ; {
		if err := ws.Write(ctx, websocket.MessageBinary, append([]byte{toBrowserMessage}, msg...)); err != nil {
			return err
		}
		if msg, err = readMessage(c.control); err != nil {
			return err
		}
	}
}

// sendSound passes on sound until the connection ends, which the others
// notice as well. When the browser is slow, quic-go drops what doesn't fit its
// queue.
func (c *Conn) sendSound(ctx context.Context, ws *websocket.Conn) {
	for {
		packet, err := c.quic.ReceiveDatagram(ctx)
		if err != nil || ws.Write(ctx, websocket.MessageBinary, append([]byte{toBrowserSound}, packet...)) != nil {
			return
		}
	}
}

func (c *Conn) sendPictures(ctx context.Context, ws *websocket.Conn) error {
	for n := uint32(0); ; n++ {
		stream, err := c.quic.AcceptUniStream(ctx)
		if err != nil {
			return err
		}
		go sendPicture(ctx, ws, n, stream)
	}
}

// sendPicture passes on one picture's stream. If the websocket fails, receive
// notices as well and ends everything.
func sendPicture(ctx context.Context, ws *websocket.Conn, n uint32, stream io.Reader) {
	buf := chunks.Get().(*[]byte)
	defer chunks.Put(buf)
	b := *buf
	b[0] = toBrowserPicture
	binary.LittleEndian.PutUint32(b[1:], n)
	for {
		size, err := stream.Read(b[pictureHeader:])
		b[5] = 0
		switch {
		case errors.Is(err, io.EOF):
			b[5] = pictureEnd
		case err != nil:
			b[5] = pictureAborted
		case size == 0:
			continue
		}
		if ws.Write(ctx, websocket.MessageBinary, b[:pictureHeader+size]) != nil || err != nil {
			return
		}
	}
}

var errBadInput = errors.New("bridge: malformed message from the browser")

// receive passes on what the browser sends. The host treats it like that of
// any client, so only the framing is checked here.
func (c *Conn) receive(ctx context.Context, ws *websocket.Conn, both *streams) error {
	var streams [fromBrowserStreams]*quic.SendStream
	for {
		kind, msg, err := ws.Read(ctx)
		if err != nil {
			return err
		}
		if kind == websocket.MessageBinary && len(msg) > 0 && msg[0] == fromBrowserStream {
			if err := both.receive(msg); err != nil {
				return err
			}
			continue
		}
		if kind != websocket.MessageBinary || len(msg) < 6 || int(msg[0]) >= len(streams) ||
			uint64(binary.LittleEndian.Uint32(msg[1:])) != uint64(len(msg)-5) {
			return errBadInput
		}
		s := &streams[msg[0]]
		if *s == nil {
			if *s, err = c.quic.OpenUniStreamSync(ctx); err != nil {
				return err
			}
		}
		if _, err := (*s).Write(msg[1:]); err != nil {
			return err
		}
	}
}

// whyClosed translates the first error into what the browser is told.
func (c *Conn) whyClosed(err error) (websocket.StatusCode, string) {
	// The connection's own end says more than what failed because of it.
	cause := context.Cause(c.quic.Context())
	var ae *quic.ApplicationError
	switch {
	case errors.As(cause, &ae) || errors.As(err, &ae):
		return CloseStatus(&Error{uint64(ae.ErrorCode), ae.ErrorMessage})
	case errors.Is(err, errBadInput):
		return websocket.StatusPolicyViolation, "malformed message"
	case websocket.CloseStatus(err) != -1:
		return websocket.StatusNormalClosure, ""
	}
	return CloseStatus(errors.New("Lost the connection to the host"))
}

// CloseStatus is how to close a websocket to tell the browser of an error,
// from Dial for example.
func CloseStatus(err error) (websocket.StatusCode, string) {
	code, reason := uint64(closeError), err.Error()
	var e *Error
	if errors.As(err, &e) && e.code < 900 {
		code = e.code
	}
	// What a websocket allows.
	for len(reason) > 123 {
		_, size := utf8.DecodeLastRuneInString(reason)
		reason = reason[:len(reason)-size]
	}
	return websocket.StatusCode(closeCodeBase + code), reason
}
