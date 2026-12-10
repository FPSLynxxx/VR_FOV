package main

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func newTestApp(t *testing.T, rateLimit int) *App {
	t.Helper()
	store, err := OpenStore(":memory:")
	if err != nil {
		t.Fatalf("OpenStore: %v", err)
	}
	t.Cleanup(func() { _ = store.Close() })
	return &App{
		cfg: ServerConfig{
			MaxBodyBytes:    8192,
			RateLimitMax:    rateLimit,
			RateLimitWindow: time.Hour,
			HashSalt:        "test-salt",
		},
		store:       store,
		limiter:     NewRateLimiter(rateLimit, time.Hour),
		readLimiter: NewRateLimiter(60, time.Minute),
		authLimiter: NewRateLimiter(30, time.Minute),
	}
}

func samplePayloads() []Payload {
	return []Payload{
		{
			Values: "50,52,55,44,50,51,48,46,49,50,51,52,50,48,46,48",
			Model:  "Index",
			Family: "OpenVR",
			IPD:    6300,
			Zoom:   1000,
			Eye:    "left",
			Gaze:   "fixed",
			Points: 16,
		},
		{
			Values: "50,44,55,52,46,48,51,50,48,46,48,50,52,51,50,49",
			Model:  "Index",
			Family: "OpenVR",
			IPD:    6300,
			Zoom:   1000,
			Eye:    "right",
			Gaze:   "fixed",
			Points: 16,
		},
		{
			Values: "50,52,55,52,50,51,51,50,49,50,51,52,52,51,50,49",
			Model:  "Index",
			Family: "OpenVR",
			IPD:    6300,
			Zoom:   1000,
			Eye:    "both",
			Gaze:   "fixed",
			Points: 16,
		},
	}
}

func TestSubmitAndIdempotency(t *testing.T) {
	app := newTestApp(t, 10)
	h := app.routes()

	body, _ := json.Marshal(samplePayloads())

	// First submission -> 201 Created
	req1 := httptest.NewRequest(http.MethodPost, "/api/fov", bytes.NewReader(body))
	req1.Header.Set("Content-Type", "application/json")
	req1.Header.Set("Idempotency-Key", "vr-fov-1764384120000")
	rec1 := httptest.NewRecorder()
	h.ServeHTTP(rec1, req1)

	if rec1.Code != http.StatusCreated {
		t.Fatalf("expected 201, got %d: %s", rec1.Code, rec1.Body.String())
	}
	var resp1 map[string]string
	if err := json.Unmarshal(rec1.Body.Bytes(), &resp1); err != nil {
		t.Fatalf("decode resp1: %v", err)
	}
	if !strings.HasPrefix(resp1["id"], "fov_") {
		t.Fatalf("unexpected id: %q", resp1["id"])
	}

	// Idempotent retry -> 200 OK with identical ID
	req2 := httptest.NewRequest(http.MethodPost, "/api/fov", bytes.NewReader(body))
	req2.Header.Set("Content-Type", "application/json")
	req2.Header.Set("Idempotency-Key", "vr-fov-1764384120000")
	rec2 := httptest.NewRecorder()
	h.ServeHTTP(rec2, req2)

	if rec2.Code != http.StatusOK {
		t.Fatalf("expected 200 on replay, got %d: %s", rec2.Code, rec2.Body.String())
	}
	var resp2 map[string]string
	_ = json.Unmarshal(rec2.Body.Bytes(), &resp2)
	if resp2["id"] != resp1["id"] {
		t.Fatalf("expected identical id %q on replay, got %q", resp1["id"], resp2["id"])
	}

	// Link-only enforcement: GET /api/fov (collection listing) must NOT be accessible.
	recList := httptest.NewRecorder()
	h.ServeHTTP(recList, httptest.NewRequest(http.MethodGet, "/api/fov", nil))
	if recList.Code == http.StatusOK {
		t.Fatalf("GET /api/fov must not list submissions; got 200")
	}

	// Link-only fetch: GET /api/fov/{id} reconstructs the full 3-eye record from the 32-byte BLOB.
	recGet := httptest.NewRecorder()
	h.ServeHTTP(recGet, httptest.NewRequest(http.MethodGet, "/api/fov/"+resp1["id"], nil))
	if recGet.Code != http.StatusOK {
		t.Fatalf("expected 200 on link fetch, got %d: %s", recGet.Code, recGet.Body.String())
	}
	if recGet.Header().Get("X-Robots-Tag") != "noindex, nofollow" {
		t.Fatalf("missing X-Robots-Tag noindex header")
	}
	var shared SharedRecord
	if err := json.Unmarshal(recGet.Body.Bytes(), &shared); err != nil {
		t.Fatalf("decode shared record: %v", err)
	}
	if shared.ID != resp1["id"] || len(shared.Payloads) != 3 {
		t.Fatalf("unexpected shared record: %+v", shared)
	}
	if shared.StereoOverlap.Degrees != 88 {
		t.Fatalf("expected overlap 88, got %d", shared.StereoOverlap.Degrees)
	}

	// Unknown ID returns 404.
	recMissing := httptest.NewRecorder()
	h.ServeHTTP(recMissing, httptest.NewRequest(http.MethodGet, "/api/fov/fov_nonexistenttoken123456", nil))
	if recMissing.Code != http.StatusNotFound {
		t.Fatalf("expected 404 for unknown id, got %d", recMissing.Code)
	}
}

func TestDiscordOwnershipAndDelete(t *testing.T) {
	app := newTestApp(t, 20)
	h := app.routes()

	// Create two Discord user sessions (Alice and Bob).
	if err := app.store.CreateSession(t.Context(), "alice-sess", SessionUser{DiscordID: "111", Username: "alice"}, time.Hour); err != nil {
		t.Fatalf("CreateSession alice: %v", err)
	}
	if err := app.store.CreateSession(t.Context(), "bob-sess", SessionUser{DiscordID: "222", Username: "bob"}, time.Hour); err != nil {
		t.Fatalf("CreateSession bob: %v", err)
	}

	// CSRF fail-closed: missing Sec-Fetch-Site/Origin must be rejected (403).
	csrfReq := httptest.NewRequest(http.MethodPost, "/api/me/token", nil)
	csrfReq.AddCookie(&http.Cookie{Name: sessionCookieName, Value: "alice-sess"})
	csrfRec := httptest.NewRecorder()
	h.ServeHTTP(csrfRec, csrfReq)
	if csrfRec.Code != http.StatusForbidden {
		t.Fatalf("expected 403 when CSRF headers missing, got %d", csrfRec.Code)
	}

	// Alice generates a personal upload token for vr-fov.exe (same-origin).
	tokReq := httptest.NewRequest(http.MethodPost, "/api/me/token", nil)
	tokReq.Header.Set("Sec-Fetch-Site", "same-origin")
	tokReq.AddCookie(&http.Cookie{Name: sessionCookieName, Value: "alice-sess"})
	tokRec := httptest.NewRecorder()
	h.ServeHTTP(tokRec, tokReq)
	if tokRec.Code != http.StatusOK {
		t.Fatalf("expected 200 generating token, got %d: %s", tokRec.Code, tokRec.Body.String())
	}
	var tokResp map[string]string
	_ = json.Unmarshal(tokRec.Body.Bytes(), &tokResp)
	token := tokResp["token"]
	if !strings.HasPrefix(token, "vrfov_") {
		t.Fatalf("unexpected upload token: %q", token)
	}

	// Alice submits an upload with her Bearer token.
	body, _ := json.Marshal(samplePayloads())
	upReq := httptest.NewRequest(http.MethodPost, "/api/fov", bytes.NewReader(body))
	upReq.Header.Set("Content-Type", "application/json")
	upReq.Header.Set("Authorization", "Bearer "+token)
	upReq.Header.Set("Idempotency-Key", "vr-fov-shared-key")
	upRec := httptest.NewRecorder()
	h.ServeHTTP(upRec, upReq)
	if upRec.Code != http.StatusCreated {
		t.Fatalf("expected 201 for authenticated upload, got %d: %s", upRec.Code, upRec.Body.String())
	}
	var upResp map[string]string
	_ = json.Unmarshal(upRec.Body.Bytes(), &upResp)
	uploadID := upResp["id"]

	// Cross-user Idempotency-Key isolation: another client using the same key MUST NOT get Alice's ID.
	otherUpReq := httptest.NewRequest(http.MethodPost, "/api/fov", bytes.NewReader(body))
	otherUpReq.RemoteAddr = "198.51.100.42:54321"
	otherUpReq.Header.Set("Content-Type", "application/json")
	otherUpReq.Header.Set("Idempotency-Key", "vr-fov-shared-key")
	otherUpRec := httptest.NewRecorder()
	h.ServeHTTP(otherUpRec, otherUpReq)
	var otherResp map[string]string
	_ = json.Unmarshal(otherUpRec.Body.Bytes(), &otherResp)
	if otherResp["id"] == uploadID {
		t.Fatalf("cross-user Idempotency-Key collision leaked Alice's ID %q", uploadID)
	}

	// Alice sees her upload in /api/me/submissions; Bob sees 0.
	aliceListReq := httptest.NewRequest(http.MethodGet, "/api/me/submissions", nil)
	aliceListReq.AddCookie(&http.Cookie{Name: sessionCookieName, Value: "alice-sess"})
	aliceListRec := httptest.NewRecorder()
	h.ServeHTTP(aliceListRec, aliceListReq)
	var aliceItems []OwnedSubmission
	_ = json.Unmarshal(aliceListRec.Body.Bytes(), &aliceItems)
	if len(aliceItems) != 1 || aliceItems[0].ID != uploadID {
		t.Fatalf("expected Alice to see 1 upload, got %+v", aliceItems)
	}

	// Bob cannot delete Alice's upload (returns 404).
	bobDelReq := httptest.NewRequest(http.MethodDelete, "/api/fov/"+uploadID, nil)
	bobDelReq.Header.Set("Sec-Fetch-Site", "same-origin")
	bobDelReq.AddCookie(&http.Cookie{Name: sessionCookieName, Value: "bob-sess"})
	bobDelRec := httptest.NewRecorder()
	h.ServeHTTP(bobDelRec, bobDelReq)
	if bobDelRec.Code != http.StatusNotFound {
		t.Fatalf("expected 404 when Bob tries to delete Alice's upload, got %d", bobDelRec.Code)
	}

	// Alice can delete her own upload (204), and it is immediately gone (404).
	aliceDelReq := httptest.NewRequest(http.MethodDelete, "/api/fov/"+uploadID, nil)
	aliceDelReq.Header.Set("Sec-Fetch-Site", "same-origin")
	aliceDelReq.AddCookie(&http.Cookie{Name: sessionCookieName, Value: "alice-sess"})
	aliceDelRec := httptest.NewRecorder()
	h.ServeHTTP(aliceDelRec, aliceDelReq)
	if aliceDelRec.Code != http.StatusNoContent {
		t.Fatalf("expected 204 when Alice deletes her upload, got %d", aliceDelRec.Code)
	}
	checkRec := httptest.NewRecorder()
	h.ServeHTTP(checkRec, httptest.NewRequest(http.MethodGet, "/api/fov/"+uploadID, nil))
	if checkRec.Code != http.StatusNotFound {
		t.Fatalf("expected 404 after deletion, got %d", checkRec.Code)
	}
}

func TestValidationRejections(t *testing.T) {
	app := newTestApp(t, 20)
	h := app.routes()

	// 1. Mismatched both-eyes max -> 422
	badBoth := samplePayloads()
	badBoth[2].Values = "99,52,55,52,50,51,51,50,49,50,51,52,52,51,50,49"
	b, _ := json.Marshal(badBoth)
	req := httptest.NewRequest(http.MethodPost, "/api/fov", bytes.NewReader(b))
	req.Header.Set("Content-Type", "application/json")
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	if rec.Code != http.StatusUnprocessableEntity {
		t.Fatalf("expected 422 for bad both-eyes, got %d", rec.Code)
	}

	// 2. Oversized body -> 413
	huge := bytes.Repeat([]byte("a"), 9000)
	reqHuge := httptest.NewRequest(http.MethodPost, "/api/fov", bytes.NewReader(huge))
	reqHuge.Header.Set("Content-Type", "application/json")
	recHuge := httptest.NewRecorder()
	h.ServeHTTP(recHuge, reqHuge)
	if recHuge.Code != http.StatusRequestEntityTooLarge {
		t.Fatalf("expected 413 for oversized body, got %d", recHuge.Code)
	}

	// 3. Unknown JSON field -> 400
	reqUnknown := httptest.NewRequest(http.MethodPost, "/api/fov", strings.NewReader(`[{"evil":true}]`))
	reqUnknown.Header.Set("Content-Type", "application/json")
	recUnknown := httptest.NewRecorder()
	h.ServeHTTP(recUnknown, reqUnknown)
	if recUnknown.Code != http.StatusBadRequest {
		t.Fatalf("expected 400 for unknown field, got %d", recUnknown.Code)
	}
}

func TestRateLimitAndHealth(t *testing.T) {
	app := newTestApp(t, 2)
	h := app.routes()

	// Health endpoint
	recHealth := httptest.NewRecorder()
	h.ServeHTTP(recHealth, httptest.NewRequest(http.MethodGet, "/api/health", nil))
	if recHealth.Code != http.StatusOK {
		t.Fatalf("expected 200 on health, got %d", recHealth.Code)
	}

	body, _ := json.Marshal(samplePayloads())
	for i := 0; i < 3; i++ {
		req := httptest.NewRequest(http.MethodPost, "/api/fov", bytes.NewReader(body))
		req.RemoteAddr = "203.0.113.10:12345"
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Idempotency-Key", "vr-fov-rl-"+string(rune('a'+i)))
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, req)
		if i < 2 && rec.Code != http.StatusCreated {
			t.Fatalf("attempt %d: expected 201, got %d", i, rec.Code)
		}
		if i == 2 && rec.Code != http.StatusTooManyRequests {
			t.Fatalf("attempt %d: expected 429, got %d", i, rec.Code)
		}
	}
}

func TestClientIPProxyTrust(t *testing.T) {
	app := newTestApp(t, 100)
	app.cfg.TrustProxy = true

	newReq := func(remote string, headers map[string]string) *http.Request {
		r := httptest.NewRequest(http.MethodPost, "/api/fov", nil)
		r.RemoteAddr = remote
		for k, v := range headers {
			r.Header.Set(k, v)
		}
		return r
	}

	// Cloudflare hop: CF-Connecting-IP carries the real visitor and wins over
	// every spoofable header.
	got := app.clientIP(newReq("198.51.100.1:1234", map[string]string{
		"CF-Connecting-IP": "203.0.113.7",
		"X-Real-IP":        "192.0.2.50",
		"X-Forwarded-For":  "192.0.2.99, 198.51.100.1",
	}))
	if got != "203.0.113.7" {
		t.Fatalf("expected CF-Connecting-IP 203.0.113.7, got %s", got)
	}

	// No Cloudflare hop: X-Real-IP is client-spoofable under Traefik and must
	// be ignored; the right-most X-Forwarded-For entry (appended by the direct
	// proxy hop) wins.
	got = app.clientIP(newReq("198.51.100.1:1234", map[string]string{
		"X-Real-IP":       "192.0.2.50",
		"X-Forwarded-For": "203.0.113.99, 198.51.100.77",
	}))
	if got != "198.51.100.77" {
		t.Fatalf("expected right-most XFF 198.51.100.77, got %s", got)
	}

	// Invalid CF-Connecting-IP falls through to X-Forwarded-For.
	got = app.clientIP(newReq("198.51.100.1:1234", map[string]string{
		"CF-Connecting-IP": "not-an-ip",
		"X-Forwarded-For":  "203.0.113.99",
	}))
	if got != "203.0.113.99" {
		t.Fatalf("expected XFF fallback 203.0.113.99, got %s", got)
	}

	// TrustProxy=false ignores all proxy headers and uses RemoteAddr.
	app.cfg.TrustProxy = false
	got = app.clientIP(newReq("198.51.100.1:1234", map[string]string{
		"CF-Connecting-IP": "203.0.113.7",
		"X-Forwarded-For":  "203.0.113.8",
	}))
	if got != "198.51.100.1" {
		t.Fatalf("expected RemoteAddr 198.51.100.1, got %s", got)
	}
}

func TestCFConnectingIPScopesIdempotency(t *testing.T) {
	app := newTestApp(t, 10)
	app.cfg.TrustProxy = true
	h := app.routes()
	body, _ := json.Marshal(samplePayloads())

	submit := func(cfIP string) *httptest.ResponseRecorder {
		req := httptest.NewRequest(http.MethodPost, "/api/fov", bytes.NewReader(body))
		req.RemoteAddr = "198.51.100.1:1234" // Cloudflare edge as seen by Traefik
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Idempotency-Key", "vr-fov-cf-same-key")
		req.Header.Set("CF-Connecting-IP", cfIP)
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, req)
		return rec
	}

	// Same idempotency key, different Cloudflare visitor IPs -> independent
	// anonymous namespaces (a:<ip hash>:), so both submissions are created.
	rec1 := submit("203.0.113.7")
	if rec1.Code != http.StatusCreated {
		t.Fatalf("expected 201 for first visitor, got %d: %s", rec1.Code, rec1.Body.String())
	}
	rec2 := submit("203.0.113.8")
	if rec2.Code != http.StatusCreated {
		t.Fatalf("expected 201 for second visitor, got %d: %s", rec2.Code, rec2.Body.String())
	}
	var resp1, resp2 map[string]string
	_ = json.Unmarshal(rec1.Body.Bytes(), &resp1)
	_ = json.Unmarshal(rec2.Body.Bytes(), &resp2)
	if resp1["id"] == resp2["id"] {
		t.Fatalf("different CF visitors must not share a capability id: %q", resp1["id"])
	}

	// Replay from the same visitor IP -> idempotent 200 with identical id.
	rec3 := submit("203.0.113.7")
	if rec3.Code != http.StatusOK {
		t.Fatalf("expected 200 on replay, got %d: %s", rec3.Code, rec3.Body.String())
	}
	var resp3 map[string]string
	_ = json.Unmarshal(rec3.Body.Bytes(), &resp3)
	if resp3["id"] != resp1["id"] {
		t.Fatalf("expected identical id %q on replay, got %q", resp1["id"], resp3["id"])
	}
}
