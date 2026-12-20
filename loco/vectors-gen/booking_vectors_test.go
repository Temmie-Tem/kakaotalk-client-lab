package booking

// Test-vector generator: copied into a scratch copy of mooo by gen-vectors.sh.

import (
	"encoding/hex"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"go.mongodb.org/mongo-driver/v2/bson"
)

type H = map[string]any

func TestEmitBookingVectors(t *testing.T) {
	out := os.Getenv("VECTOR_OUT")
	if out == "" {
		t.Skip("VECTOR_OUT unset")
	}
	fx := loadBootstrapFixture(t)
	v := H{}
	mk := func(d bson.D) []byte { b, err := bson.Marshal(d); if err != nil { t.Fatal(err) }; return b }

	var gc []H
	for _, c := range fx.GetConfRequests {
		b, err := GetConfRequest{MCCMNC: c.Input.MCCMNC, Model: c.Input.Model, OS: c.Input.OS, UserID: c.Input.UserID}.MarshalBSON()
		if err != nil {
			t.Fatal(err)
		}
		gc = append(gc, H{"name": c.Name, "mccmnc": c.Input.MCCMNC, "model": c.Input.Model, "os": c.Input.OS, "user_id": c.Input.UserID, "body": hex.EncodeToString(b)})
	}
	v["getconf_request"] = gc

	var ci []H
	for _, c := range fx.CheckinRequests {
		in := c.Input
		b, err := CheckinRequest{UserID: in.UserID, OS: in.OS, NType: in.NType, AppVer: in.AppVer, MCCMNC: in.MCCMNC, Lang: in.Lang, CountryISO: in.CountryISO, UseSub: in.UseSub}.MarshalBSON()
		if err != nil {
			t.Fatal(err)
		}
		ci = append(ci, H{"name": c.Name, "user_id": in.UserID, "os": in.OS, "ntype": in.NType, "app_ver": in.AppVer, "mccmnc": in.MCCMNC, "lang": in.Lang, "country_iso": in.CountryISO, "use_sub": in.UseSub, "body": hex.EncodeToString(b)})
	}
	v["checkin_request"] = ci

	var bt []H
	for _, c := range fx.BookingTargets {
		body := extJSONToBSON(t, c.Body)
		hosts, ports, err := DecodeBookingTargets(body)
		e := H{"name": c.Name, "body": hex.EncodeToString(body)}
		if err != nil {
			e["error"] = true
		} else {
			e["hosts"], e["ports"] = hosts, ports
		}
		bt = append(bt, e)
	}
	v["booking_targets"] = bt

	var ce []H
	for _, c := range fx.CheckinEndpoints {
		body := extJSONToBSON(t, c.Body)
		host, port, err := DecodeCheckinEndpoint(body)
		e := H{"name": c.Name, "body": hex.EncodeToString(body)}
		if err != nil {
			e["error"] = true
		} else {
			e["host"], e["port"] = host, port
		}
		ce = append(ce, e)
	}
	v["checkin_endpoint"] = ce

	ticket := bson.E{Key: "ticket", Value: bson.D{{Key: "lsl", Value: bson.A{"ticket.example.test"}}}}
	ports := bson.E{Key: "ports", Value: bson.A{int32(443)}}
	wifiBodies := []struct {
		name string
		body []byte
	}{
		{"observed_shape", mk(bson.D{ticket, {Key: "wifi", Value: bson.D{ports, {Key: "fgPingItv", Value: int32(180)}, {Key: "recvHeaderTimeout", Value: int32(30)}}}})},
		{"server_values", mk(bson.D{ticket, {Key: "wifi", Value: bson.D{ports, {Key: "fgPingItv", Value: int32(90)}, {Key: "recvHeaderTimeout", Value: int32(5)}}}})},
		{"zero", mk(bson.D{ticket, {Key: "wifi", Value: bson.D{ports, {Key: "fgPingItv", Value: int32(0)}, {Key: "recvHeaderTimeout", Value: int32(0)}}}})},
		{"negative", mk(bson.D{ticket, {Key: "wifi", Value: bson.D{ports, {Key: "fgPingItv", Value: int32(-1)}, {Key: "recvHeaderTimeout", Value: int32(-1)}}}})},
		{"absent", mk(bson.D{ticket, {Key: "wifi", Value: bson.D{ports}}})},
		{"int64", mk(bson.D{ticket, {Key: "wifi", Value: bson.D{ports, {Key: "fgPingItv", Value: int64(60)}, {Key: "recvHeaderTimeout", Value: int64(60)}}}})},
		{"string", mk(bson.D{ticket, {Key: "wifi", Value: bson.D{ports, {Key: "fgPingItv", Value: "180"}, {Key: "recvHeaderTimeout", Value: "9"}}}})},
		{"no_wifi", mk(bson.D{{Key: "status", Value: int32(0)}})},
		{"wifi_not_doc", mk(bson.D{{Key: "wifi", Value: int32(1)}})},
	}
	var ws []H
	for _, c := range wifiBodies {
		ws = append(ws, H{"name": c.name, "body": hex.EncodeToString(c.body),
			"fg_ping_secs":         int64(DecodeForegroundPingInterval(c.body).Seconds()),
			"recv_header_timeout_secs": int64(DecodeReceiveHeaderTimeout(c.body).Seconds())})
	}
	v["getconf_timers"] = ws

	var cx []H
	for _, c := range []struct {
		name string
		body []byte
	}{
		{"int32", mk(bson.D{{Key: "cacheExpire", Value: int32(86400)}})},
		{"int64", mk(bson.D{{Key: "cacheExpire", Value: int64(600)}})},
		{"zero", mk(bson.D{{Key: "cacheExpire", Value: int32(0)}})},
		{"negative", mk(bson.D{{Key: "cacheExpire", Value: int64(-5)}})},
		{"double", mk(bson.D{{Key: "cacheExpire", Value: 60.0}})},
		{"absent", mk(bson.D{{Key: "host", Value: "x"}})},
	} {
		cx = append(cx, H{"name": c.name, "body": hex.EncodeToString(c.body), "secs": int64(DecodeCheckinCacheExpire(c.body).Seconds())})
	}
	v["checkin_cache_expire"] = cx

	b, _ := json.MarshalIndent(v, "", " ")
	if err := os.WriteFile(filepath.Join(out, "booking.json"), b, 0o644); err != nil {
		t.Fatal(err)
	}
}
