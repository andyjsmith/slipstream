package bridge

import (
	"context"
	"crypto/sha256"
	"crypto/tls"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net"
	"strings"
	"time"

	"github.com/quic-go/quic-go"
)

// DefaultPort is the UDP port a host listens on.
const DefaultPort = "47800"

// Reasons a host closes a connection for.
const (
	closeDone    = 0
	closeRefused = 1
	closeError   = 3
	closeVersion = 6
)

// Target says what to connect to, and as whom.
type Target struct {
	// Addr is the host and port.
	Addr string
	// Fingerprint is the SHA-256 of the certificate the host must show.
	Fingerprint [sha256.Size]byte
	// Machine is the virtual machine there: on Proxmox, its number. Empty for
	// the host's own desktop.
	Machine string
	// User and Password are an account on the host. On Proxmox that can also be
	// an API token, as user@realm!name and its secret.
	User, Password string
	// Token is the secret part of a pairing key. If set, it takes the place of
	// User and Password. See ParseKey.
	Token []byte
}

// ParseKey takes apart a pairing key, as slip-host --show-key prints it, into
// what Target needs.
func ParseKey(key string) (fingerprint [sha256.Size]byte, token []byte, err error) {
	b, err := hex.DecodeString(strings.TrimSpace(key))
	if err != nil || len(b) != 64 {
		return fingerprint, nil, errors.New("a pairing key is 128 hex characters")
	}
	return [sha256.Size]byte(b[32:]), b[:32], nil
}

// Error is a failure to connect that can be told to the user as it is.
type Error struct {
	code   uint64
	reason string
}

func (e *Error) Error() string { return e.reason }

// Conn is a connection that is logged in.
type Conn struct {
	quic    *quic.Conn
	control *quic.Stream
	// welcome is the host's first message, for the browser.
	welcome []byte
	// port is the local UDP port, which belongs to this connection alone.
	port *quic.Transport
}

// handoff is where the host sends a client on to: each machine has a process
// of its own there, which shows another certificate and takes a token.
type handoff struct {
	token       []byte
	fingerprint [sha256.Size]byte
}

// ErrWrongHost says that the host showed another certificate than
// Target.Fingerprint. Nothing was sent to it.
var ErrWrongHost error = &Error{closeRefused, "The Slipstream host's certificate isn't the expected one."}

const (
	// handoffPause is how long the host is given to redirect the port. Until
	// it has, the first process answers, with the wrong certificate.
	handoffPause = 30 * time.Millisecond
	handoffTries = 30
)

// Dial connects and logs in. The login is only sent to a host with the right
// certificate.
func Dial(ctx context.Context, t Target) (*Conn, error) {
	addr, err := net.ResolveUDPAddr("udp", t.Addr)
	if err != nil {
		return nil, &Error{closeError, fmt.Sprintf("Can't find the host: %v", err)}
	}
	udp, err := net.ListenUDP("udp", nil)
	if err != nil {
		return nil, err
	}
	// The host tells by the port that a second connection belongs to a handoff.
	port := &quic.Transport{Conn: udp}
	c, err := dial(ctx, port, addr, t)
	if err != nil {
		closePort(port)
		return nil, err
	}
	return c, nil
}

func dial(ctx context.Context, port *quic.Transport, addr *net.UDPAddr, t Target) (*Conn, error) {
	qc, err := connect(ctx, port, addr, t.Fingerprint)
	if err != nil {
		return nil, err
	}
	c, next, err := login(ctx, qc, hello{machine: t.Machine, user: t.User, password: t.Password, token: t.Token})
	if next == nil {
		return finish(c, qc, port, err)
	}
	qc.CloseWithError(closeDone, "going on")
	for try := 0; ; try++ {
		select {
		case <-time.After(handoffPause):
		case <-ctx.Done():
			return nil, ctx.Err()
		}
		qc, err = connect(ctx, port, addr, next.fingerprint)
		if err == nil {
			break
		}
		if !errors.Is(err, ErrWrongHost) || try == handoffTries {
			return nil, fmt.Errorf("bridge: after the handoff: %w", err)
		}
	}
	c, next, err = login(ctx, qc, hello{machine: t.Machine, token: next.token})
	if next != nil {
		err = errors.New("bridge: the host keeps sending us on")
	}
	return finish(c, qc, port, err)
}

func finish(c *Conn, qc *quic.Conn, port *quic.Transport, err error) (*Conn, error) {
	if err != nil {
		qc.CloseWithError(closeDone, "")
		return nil, err
	}
	c.port = port
	return c, nil
}

// connect opens a connection to a host with the given certificate.
func connect(ctx context.Context, port *quic.Transport, addr *net.UDPAddr, fingerprint [sha256.Size]byte) (*quic.Conn, error) {
	mismatch := false
	qc, err := port.Dial(ctx, addr, &tls.Config{
		ServerName: "slip-host",
		MinVersion: tls.VersionTLS13,
		NextProtos: []string{alpn(), versionALPN},
		// The fingerprint takes the place of a chain of trust. That the host
		// has the certificate's key is checked all the same.
		InsecureSkipVerify: true,
		VerifyConnection: func(cs tls.ConnectionState) error {
			if len(cs.PeerCertificates) == 0 || sha256.Sum256(cs.PeerCertificates[0].Raw) != fingerprint {
				mismatch = true
				return errors.New("certificate fingerprint mismatch")
			}
			return nil
		},
	}, &quic.Config{
		HandshakeIdleTimeout: 8 * time.Second,
		MaxIdleTimeout:       5 * time.Second,
		KeepAlivePeriod:      time.Second,
		EnableDatagrams:      true, // sound
		// One per picture. The host only has a few on the way at a time.
		MaxIncomingUniStreams: 64,
		// Pictures come in bursts, but when the browser is slow these windows
		// are all that is kept here for it: the host has to wait.
		InitialStreamReceiveWindow: 2 << 20,
		MaxStreamReceiveWindow:     8 << 20,
		// Files that the user hasn't asked for yet wait in one of these.
		InitialConnectionReceiveWindow: 6 << 20,
		MaxConnectionReceiveWindow:     16 << 20,
	})
	var te *quic.TransportError
	switch {
	case err == nil:
		return qc, nil
	case mismatch:
		return nil, ErrWrongHost
	case errors.As(err, &te) && te.ErrorCode == 0x100+120: // TLS alert: no_application_protocol
		return nil, &Error{closeVersion, versionMismatch("")}
	}
	return nil, &Error{closeError, fmt.Sprintf("Can't reach Slipstream (UDP %s): %v", addr, err)}
}

// login says hello. The answer is a connection, or where to go instead.
func login(ctx context.Context, qc *quic.Conn, h hello) (*Conn, *handoff, error) {
	if qc.ConnectionState().TLS.NegotiatedProtocol == versionALPN {
		about := ""
		select {
		case <-qc.Context().Done():
			var ae *quic.ApplicationError
			if errors.As(context.Cause(qc.Context()), &ae) {
				about = ae.ErrorMessage
			}
		case <-time.After(3 * time.Second):
		case <-ctx.Done():
		}
		return nil, nil, &Error{closeVersion, versionMismatch(about)}
	}
	control, err := qc.OpenStreamSync(ctx)
	if err != nil {
		return nil, nil, err
	}
	if deadline, ok := ctx.Deadline(); ok {
		control.SetDeadline(deadline)
	}
	if _, err := control.Write(frameMessage(h.encode())); err != nil {
		return nil, nil, fmt.Errorf("bridge: send login: %w", err)
	}
	for {
		msg, err := readMessage(control)
		if err != nil {
			return nil, nil, fmt.Errorf("bridge: read login answer: %w", err)
		}
		kind, rest, err := takeUvarint(msg)
		if err != nil {
			return nil, nil, err
		}
		switch kind {
		case msgWelcome:
			control.SetDeadline(time.Time{})
			return &Conn{quic: qc, control: control, welcome: msg}, nil, nil
		case msgRejected:
			_, rest, err := takeUvarint(rest)
			if err != nil {
				return nil, nil, err
			}
			why, _, err := takeString(rest)
			if err != nil {
				return nil, nil, err
			}
			return nil, nil, &Error{closeRefused, "Slipstream refused the connection: " + why}
		case msgWait:
		case msgHandoff:
			if len(rest) != 32+sha256.Size {
				return nil, nil, errMalformed
			}
			return nil, &handoff{token: rest[:32], fingerprint: [sha256.Size]byte(rest[32:])}, nil
		default:
			return nil, nil, errMalformed
		}
	}
}

// versionMismatch explains that the host has another protocol version. about
// is what the host said: its protocol and release, such as "7 0.4.0".
func versionMismatch(about string) string {
	theirs := "another protocol version"
	if f := strings.Fields(about); len(f) >= 2 && len(f[0]) <= 5 && len(f[1]) <= 40 {
		theirs = fmt.Sprintf("protocol version %s (Slipstream %s)", f[0], f[1])
	}
	return fmt.Sprintf("The host speaks Slipstream's %s, but this server needs %d. Update the older one.", theirs, ProtocolVersion)
}

// Close ends the connection.
func (c *Conn) Close() error {
	err := c.quic.CloseWithError(closeDone, "")
	closePort(c.port)
	return err
}

func closePort(port *quic.Transport) {
	port.Close()
	// A Transport leaves a socket it didn't open itself alone.
	port.Conn.Close()
}

var _ io.Closer = (*Conn)(nil)
