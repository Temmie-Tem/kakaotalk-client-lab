package loco

// Test-vector generator: copied into a scratch copy of mooo by gen-vectors.sh.
// It only calls mooo's codec with synthetic inputs and writes JSON.

import (
	"bytes"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha1"
	"crypto/x509"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"testing"

	"go.mongodb.org/mongo-driver/v2/bson"
)

type H = map[string]any

func errName(err error) string {
	switch {
	case err == nil:
		return ""
	case errors.Is(err, ErrInvalidMethod):
		return "invalid_method"
	case errors.Is(err, ErrBodyTooLarge):
		return "body_too_large"
	case errors.Is(err, ErrInvalidFrame):
		return "invalid_frame"
	case errors.Is(err, ErrCiphertextTooLarge):
		return "ciphertext_too_large"
	case errors.Is(err, ErrInvalidSecureEnvelope):
		return "invalid_envelope"
	case errors.Is(err, ErrBufferTooLarge):
		return "buffer_too_large"
	case errors.Is(err, ErrProducerFailed):
		return "producer_failed"
	case errors.Is(err, ErrMissingStatus):
		return "missing_status"
	}
	return "other:" + err.Error()
}

func hx(b []byte) string { return hex.EncodeToString(b) }

func headerJSON(h Header) H {
	return H{"packet_id": h.PacketID, "status": h.Status, "method": h.Method, "body_type": h.BodyType, "body_len": h.BodyLen}
}

func TestEmitLocoVectors(t *testing.T) {
	out := os.Getenv("VECTOR_OUT")
	if out == "" {
		t.Skip("VECTOR_OUT unset")
	}
	v := H{}

	// Header marshal.
	var headers []H
	for _, h := range []Header{
		{PacketID: 0x11223344, Status: 0x5566, Method: "TEST", BodyType: 0x77, BodyLen: 0x8899aabb},
		{PacketID: 1, Method: "GETCONF"},
		{PacketID: 2, Method: "CHECKIN", BodyLen: 200},
		{PacketID: 0xffffffff, Status: 0xffff, Method: "ABCDEFGHIJK", BodyType: 0xff, BodyLen: 0xffffffff},
		{PacketID: 3, Method: "LOGINLIST"},
		{Method: ""},
		{Method: "ABCDEFGHIJKL"},
		{Method: "A\x00B"},
		{Method: "\u00e9"},
		{Method: "\x7f"},
	} {
		b, err := h.MarshalBinary()
		e := headerJSON(h)
		if err != nil {
			e["error"] = errName(err)
		} else {
			e["hex"] = hx(b)
		}
		headers = append(headers, e)
	}
	v["header_marshal"] = headers

	// Packet marshal (body length is derived from the body).
	var packets []H
	for _, c := range []struct {
		p   Packet
		max uint32
	}{
		{Packet{Header: Header{PacketID: 7, Method: "PING", BodyLen: 99}, Body: []byte{1, 2, 3}}, 8},
		{Packet{Header: Header{PacketID: 8, Status: 0, Method: "WRITE"}, Body: []byte("hello")}, 0},
		{Packet{Header: Header{PacketID: 9, Method: "PING"}}, 0},
		{Packet{Header: Header{PacketID: 10, Method: "BIG"}, Body: make([]byte, 9)}, 8},
		{Packet{Header: Header{PacketID: 11, Method: "EXACT"}, Body: make([]byte, 8)}, 8},
	} {
		e := headerJSON(c.p.Header)
		e["body_hex"] = hx(c.p.Body)
		e["max_body"] = c.max
		b, err := c.p.MarshalBinary(c.max)
		if err != nil {
			e["error"] = errName(err)
		} else {
			e["hex"] = hx(b)
		}
		packets = append(packets, e)
	}
	v["packet_marshal"] = packets

	// Header parse.
	base, _ := (Header{PacketID: 0x01020304, Status: 0x0506, Method: "MSG", BodyType: 0, BodyLen: 64}).MarshalBinary()
	mut := func(f func([]byte) []byte) []byte { c := append([]byte(nil), base...); return f(c) }
	full, _ := (Header{PacketID: 5, Method: "ABCDEFGHIJK", BodyLen: 0}).MarshalBinary()
	parseInputs := []struct {
		name string
		b    []byte
		max  uint32
	}{
		{"valid", base, 64},
		{"valid_default_max", base, 0},
		{"full_method", full, 0},
		{"body_over_max", base, 63},
		{"short", base[:21], 0},
		{"empty", nil, 0},
		{"longer_than_header", append(append([]byte(nil), base...), 1, 2, 3), 64},
		{"empty_method", mut(func(c []byte) []byte { c[6] = 0; c[7] = 0; c[8] = 0; return c }), 0},
		{"nonzero_padding", mut(func(c []byte) []byte { c[10] = 'X'; return c }), 0},
		{"padding_after_nul", mut(func(c []byte) []byte { c[16] = 1; return c }), 0},
		{"high_byte", mut(func(c []byte) []byte { c[7] = 0x80; return c }), 0},
		{"body_type_nonzero", mut(func(c []byte) []byte { c[17] = 0x08; return c }), 0},
		{"over_default_max", mut(func(c []byte) []byte { binary.LittleEndian.PutUint32(c[18:], DefaultMaxBody+1); return c }), 0},
		{"at_default_max", mut(func(c []byte) []byte { binary.LittleEndian.PutUint32(c[18:], DefaultMaxBody); return c }), 0},
	}
	var parses []H
	for _, c := range parseInputs {
		h, err := ParseHeader(c.b, c.max)
		e := H{"name": c.name, "hex": hx(c.b), "max_body": c.max}
		if err != nil {
			e["error"] = errName(err)
		} else {
			e["header"] = headerJSON(h)
		}
		parses = append(parses, e)
	}
	v["header_parse"] = parses

	// SecureV3 encrypt with a deterministic nonce source.
	key := []byte("0123456789abcdef")
	frame, _ := (Packet{Header: Header{PacketID: 1, Method: "LOGINLIST"}, Body: []byte{5, 0, 0, 0, 0}}).MarshalBinary(0)
	var encs []H
	for _, c := range []struct {
		key, nonce, plain []byte
		max               uint32
	}{
		{key, []byte("123456789012"), []byte("synthetic V2SL payload"), 1024},
		{key, []byte("123456789012"), []byte("synthetic V2SL payload"), 50},
		{key, []byte("123456789012"), []byte("synthetic V2SL payload"), 49},
		{key, bytes.Repeat([]byte{0}, 12), nil, 0},
		{bytes.Repeat([]byte{0x41}, 16), bytes.Repeat([]byte{0x22}, 12), frame, 0},
		{bytes.Repeat([]byte{0xa5}, 16), []byte("nonce-nonce!"), bytes.Repeat([]byte("한글 이모지 🙂 "), 40), 0},
	} {
		s, err := NewSecureV3WithKey(c.key, bytes.NewReader(c.nonce), c.max)
		if err != nil {
			t.Fatal(err)
		}
		e := H{"key": hx(c.key), "nonce": hx(c.nonce), "plaintext": hx(c.plain), "max": c.max}
		got, err := s.Encrypt(c.plain)
		if err != nil {
			e["error"] = errName(err)
		} else {
			e["envelope"] = hx(got)
		}
		encs = append(encs, e)
	}
	v["secure_encrypt"] = encs

	// SecureV3 decrypt, including rejection cases.
	s, _ := NewSecureV3WithKey(key, bytes.NewReader([]byte("123456789012")), 1024)
	good, _ := s.Encrypt([]byte("synthetic V2SL payload"))
	flip := func(i int) []byte { c := append([]byte(nil), good...); c[i] ^= 1; return c }
	lenMismatch := append([]byte(nil), good...)
	binary.LittleEndian.PutUint32(lenMismatch, uint32(len(good)-4+1))
	var decs []H
	for _, c := range []struct {
		name string
		key  []byte
		env  []byte
		max  uint32
	}{
		{"valid", key, good, 1024},
		{"nonce_flip", key, flip(4), 1024},
		{"ciphertext_flip", key, flip(16), 1024},
		{"tag_flip", key, flip(len(good) - 1), 1024},
		{"wrong_key", []byte("fedcba9876543210"), good, 1024},
		{"length_mismatch", key, lenMismatch, 1024},
		{"truncated", key, good[:len(good)-1], 1024},
		{"too_short", key, good[:31], 1024},
		{"over_max", key, good, 49},
		{"at_max", key, good, 50},
		{"trailing_byte", key, append(append([]byte(nil), good...), 0), 1024},
	} {
		d, _ := NewSecureV3WithKey(c.key, nil, c.max)
		e := H{"name": c.name, "key": hx(c.key), "envelope": hx(c.env), "max": c.max}
		p, err := d.Decrypt(c.env)
		if err != nil {
			e["error"] = errName(err)
		} else {
			e["plaintext"] = hx(p)
		}
		decs = append(decs, e)
	}
	v["secure_decrypt"] = decs

	// Handshake: RSA-OAEP output is randomized, so record its framing and the
	// embedded public key; separately record an OAEP-SHA1 vector under a
	// throwaway test key so the Rust side can check the padding parameters.
	sv3, _ := NewSecureV3WithKey(key, nil, 0)
	hs, err := sv3.Handshake()
	if err != nil {
		t.Fatal(err)
	}
	der, _ := base64.StdEncoding.DecodeString(v3PublicKeyDERBase64)
	testKey, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	ct, err := rsa.EncryptOAEP(sha1.New(), rand.Reader, &testKey.PublicKey, key, nil)
	if err != nil {
		t.Fatal(err)
	}
	v["handshake"] = H{
		"length":          len(hs),
		"prefix":          hx(hs[:12]),
		"public_key_der":  hx(der),
		"test_private_der": hx(x509.MarshalPKCS1PrivateKey(testKey)),
		"test_public_der": hx(x509.MarshalPKCS1PublicKey(&testKey.PublicKey)),
		"test_key":        hx(key),
		"test_ciphertext": hx(ct),
	}

	// Producer.
	one, _ := (Packet{Header: Header{PacketID: 1, Method: "ONE"}, Body: []byte("abc")}).MarshalBinary(64)
	two, _ := (Packet{Header: Header{PacketID: 2, Method: "TWO"}, Body: []byte("defg")}).MarshalBinary(64)
	empty, _ := (Packet{Header: Header{PacketID: 3, Method: "NIL"}}).MarshalBinary(64)
	bad := append([]byte(nil), one...)
	bad[10] = 'X'
	big, _ := (Header{PacketID: 4, Method: "BIG", BodyLen: 65}).MarshalBinary()
	cat := func(parts ...[]byte) []byte { var o []byte; for _, p := range parts { o = append(o, p...) }; return o }
	var prods []H
	for _, c := range []struct {
		name           string
		maxBody, maxBuf uint32
		chunks         [][]byte
	}{
		{"split_across_supplies", 64, 256, [][]byte{one[:7], one[7:HeaderSize], one[HeaderSize:], two[:HeaderSize-1], two[HeaderSize-1:]}},
		{"coalesced", 64, 256, [][]byte{cat(one, two, empty)}},
		{"empty_body_then_partial", 64, 256, [][]byte{cat(empty, two[:HeaderSize+1]), two[HeaderSize+1:]}},
		{"byte_by_byte", 64, 256, func() [][]byte { var o [][]byte; for i := range one { o = append(o, one[i:i+1]) }; return o }()},
		{"buffer_limit", 64, HeaderSize + 2, [][]byte{one[:HeaderSize-1], one[HeaderSize-1:], nil}},
		{"malformed_header_fails_closed", 64, 256, [][]byte{one, bad, two}},
		{"body_over_max", 64, 256, [][]byte{big, two}},
		{"header_then_body_later", 64, 256, [][]byte{two[:HeaderSize], nil, two[HeaderSize:]}},
	} {
		p := NewProducer(c.maxBody, c.maxBuf)
		var steps []H
		for _, ch := range c.chunks {
			var events []string
			err := p.Feed(ch, func(h Header) { events = append(events, "H "+h.Method) }, func(pk Packet) {
				events = append(events, "P "+pk.Header.Method+" "+hx(pk.Body))
			})
			st := H{"chunk": hx(ch), "events": events, "buffered": p.Buffered()}
			if events == nil {
				st["events"] = []string{}
			}
			if err != nil {
				st["error"] = errName(err)
			}
			steps = append(steps, st)
		}
		prods = append(prods, H{"name": c.name, "max_body": c.maxBody, "max_buffer": c.maxBuf, "steps": steps})
	}
	v["producer"] = prods

	// Status field.
	mk := func(d bson.D) []byte { b, _ := bson.Marshal(d); return b }
	var stats []H
	for _, c := range []struct {
		name string
		body []byte
	}{
		{"int32_zero", mk(bson.D{{Key: "status", Value: int32(0)}})},
		{"int32_negative", mk(bson.D{{Key: "a", Value: "x"}, {Key: "status", Value: int32(-950)}})},
		{"int64_in_range", mk(bson.D{{Key: "status", Value: int64(-203)}})},
		{"int64_out_of_range", mk(bson.D{{Key: "status", Value: int64(1) << 40}})},
		{"double", mk(bson.D{{Key: "status", Value: 0.0}})},
		{"string", mk(bson.D{{Key: "status", Value: "0"}})},
		{"absent", mk(bson.D{{Key: "other", Value: int32(0)}})},
		{"empty_body", nil},
	} {
		st, err := Status(Packet{Body: c.body})
		e := H{"name": c.name, "body": hx(c.body)}
		if err != nil {
			e["error"] = errName(err)
		} else {
			e["status"] = st
		}
		stats = append(stats, e)
	}
	v["status"] = stats

	b, _ := json.MarshalIndent(v, "", " ")
	if err := os.WriteFile(filepath.Join(out, "loco.json"), b, 0o644); err != nil {
		t.Fatal(err)
	}
}
