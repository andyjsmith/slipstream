package bridge

import (
	"context"
	"encoding/binary"
	"errors"
	"io"
	"sync"
	"time"

	"github.com/coder/websocket"
	"github.com/quic-go/quic-go"
)

// Streams in both directions carry files and images. Each side may open them.
// Their messages look the same both ways, after the first byte: a 32-bit
// little-endian number that tells streams apart, a byte that says what this is,
// and the bytes that belong to it. The browser's numbers are odd, the host's
// are even.
const (
	streamData = 0
	// streamEnd says that nothing comes after the bytes in this message.
	streamEnd = 1
	// streamAborted ends the stream in both directions.
	streamAborted = 2
	// streamTaken allows the other side to send more: a 32-bit number of bytes
	// that were dealt with.
	streamTaken = 3
	// streamOpen is the first message of a new stream.
	streamOpen = 4
)

const (
	streamHeader = 6
	// maxStreams is how many the browser may have open.
	maxStreams = 16
	// maxQueue is how many messages of a stream may wait for the host. The
	// browser's window is half of that at most.
	maxQueue = 2 * maxWindow / chunkSize
)

type streams struct {
	ctx  context.Context
	conn *Conn
	ws   *websocket.Conn
	mu   sync.Mutex
	open map[uint32]*stream
}

type stream struct {
	id    uint32
	of    *streams
	queue chan []byte // from the browser, each starting with what it is
	pace  *pace
	stop  context.CancelFunc
	ctx   context.Context
}

func (s *streams) add(id uint32) *stream {
	st := &stream{id: id, of: s, queue: make(chan []byte, maxQueue), pace: newPace()}
	st.ctx, st.stop = context.WithCancel(s.ctx)
	s.mu.Lock()
	defer s.mu.Unlock()
	s.open[id] = st
	return st
}

// accept passes on the streams that the host opens.
func (s *streams) accept() {
	for id := uint32(0); ; id += 2 {
		q, err := s.conn.quic.AcceptStream(s.ctx)
		if err != nil {
			return
		}
		st := s.add(id)
		if st.send(streamOpen, nil) != nil {
			return
		}
		go st.run(q)
	}
}

// receive takes a message from the browser. It never waits: that would hold up
// the mouse.
func (s *streams) receive(msg []byte) error {
	if len(msg) < streamHeader || len(msg) > streamHeader+chunkSize {
		return errBadInput
	}
	id, kind := binary.LittleEndian.Uint32(msg[1:]), msg[5]
	s.mu.Lock()
	st, count := s.open[id], len(s.open)
	s.mu.Unlock()
	switch {
	case kind == streamOpen:
		if st != nil || id%2 == 0 || count >= maxStreams {
			return errBadInput
		}
		st = s.add(id)
		go func() {
			q, err := s.conn.quic.OpenStreamSync(st.ctx)
			if err != nil {
				st.close()
				return
			}
			st.run(q)
		}()
	case st == nil:
		// It just ended here, which the browser didn't know yet.
	case kind == streamAborted:
		st.stop()
	case kind == streamTaken:
		if len(msg) != streamHeader+4 {
			return errBadInput
		}
		st.pace.taken(int(binary.LittleEndian.Uint32(msg[streamHeader:])))
	case kind == streamData || kind == streamEnd:
		select {
		case st.queue <- msg[5:]:
		default:
			return errBadInput // more than it was allowed to send
		}
	default:
		return errBadInput
	}
	return nil
}

func (st *stream) close() {
	st.stop()
	st.of.mu.Lock()
	defer st.of.mu.Unlock()
	delete(st.of.open, st.id)
}

func (st *stream) send(kind byte, data []byte) error {
	b := append([]byte{toBrowserStream, 0, 0, 0, 0, kind}, data...)
	binary.LittleEndian.PutUint32(b[1:], st.id)
	return st.of.ws.Write(st.of.ctx, websocket.MessageBinary, b)
}

// run carries the stream until both directions have ended, or either side
// gives it up.
func (st *stream) run(q *quic.Stream) {
	defer st.close()
	giveUp := context.AfterFunc(st.ctx, func() {
		q.CancelRead(1)
		q.CancelWrite(1)
	})
	defer giveUp()
	up := make(chan struct{})
	go func() {
		defer close(up)
		st.toHost(q)
	}()
	if st.toBrowser(q) != nil {
		st.stop()
	}
	<-up
}

func (st *stream) toHost(q *quic.Stream) {
	refused := false
	for {
		select {
		case <-st.ctx.Done():
			return
		case msg := <-st.queue:
			if data := msg[1:]; !refused && len(data) > 0 {
				if _, err := q.Write(data); err != nil {
					// The host wants no more. Its answer says why, and goes the other way.
					refused = true
				} else {
					st.send(streamTaken, binary.LittleEndian.AppendUint32(nil, uint32(len(data))))
				}
			}
			if msg[0] == streamEnd {
				if !refused {
					q.Close()
				}
				return
			}
		}
	}
}

func (st *stream) toBrowser(q *quic.Stream) error {
	buf := make([]byte, chunkSize)
	for {
		if err := st.pace.wait(st.ctx); err != nil {
			return err
		}
		n, err := q.Read(buf)
		if n > 0 {
			st.pace.sent(n)
			if err := st.send(streamData, buf[:n]); err != nil {
				return err
			}
		}
		if errors.Is(err, io.EOF) {
			return st.send(streamEnd, nil)
		}
		if err != nil {
			st.send(streamAborted, nil)
			return err
		}
	}
}

const (
	minWindow = 64 << 10
	maxWindow = 2 << 20
	// queueing is how much longer than at best a piece may take. Pictures wait
	// behind these pieces, for they share one connection.
	queueing = 40 * time.Millisecond
)

// pace limits how much is on its way. web/src/streams.ts does the same.
type pace struct {
	mu     sync.Mutex
	window int
	onWay  int
	pieces []piece
	best   time.Duration
	shrunk time.Time
	more   chan struct{}
}

type piece struct {
	size int
	at   time.Time
}

func newPace() *pace {
	return &pace{window: 4 * minWindow, best: time.Hour, more: make(chan struct{}, 1)}
}

// wait returns once another piece may be sent.
func (p *pace) wait(ctx context.Context) error {
	for {
		p.mu.Lock()
		ok := p.onWay < p.window
		p.mu.Unlock()
		if ok {
			return ctx.Err()
		}
		select {
		case <-p.more:
		case <-ctx.Done():
			return ctx.Err()
		}
	}
}

func (p *pace) sent(size int) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.onWay += size
	p.pieces = append(p.pieces, piece{size, time.Now()})
}

func (p *pace) taken(size int) {
	p.mu.Lock()
	defer p.mu.Unlock()
	now := time.Now()
	for size > 0 && len(p.pieces) > 0 {
		first := &p.pieces[0]
		n := min(size, first.size)
		size -= n
		first.size -= n
		p.onWay -= n
		if first.size > 0 {
			break
		}
		took := now.Sub(first.at)
		p.pieces = p.pieces[1:]
		p.best = min(p.best, took)
		if took <= p.best+queueing {
			p.window = min(maxWindow, p.window+n)
		} else if now.Sub(p.shrunk) > took {
			p.window, p.shrunk = max(minWindow, p.window*3/4), now
		}
	}
	select {
	case p.more <- struct{}{}:
	default:
	}
}
