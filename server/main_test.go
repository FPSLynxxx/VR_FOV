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
		store:   store,
		limiter: NewRateLimiter(rateLimit, time.Hour),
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

	// GET /api/fov returns exactly 1 submission with expected summary
	reqList := httptest.NewRequest(http.MethodGet, "/api/fov?model=Index&gaze=fixed", nil)
	recList := httptest.NewRecorder()
	h.ServeHTTP(recList, reqList)
	if recList.Code != http.StatusOK {
		t.Fatalf("expected 200 on list, got %d", recList.Code)
	}
	var list []PublicSubmission
	if err := json.Unmarshal(recList.Body.Bytes(), &list); err != nil {
		t.Fatalf("decode list: %v", err)
	}
	if len(list) != 1 {
		t.Fatalf("expected 1 submission, got %d", len(list))
	}
	if list[0].HorizontalDeg != 104 || list[0].VerticalDeg != 105 || list[0].OverlapDeg != 88 {
		t.Fatalf("unexpected summary: H=%d V=%d Overlap=%d", list[0].HorizontalDeg, list[0].VerticalDeg, list[0].OverlapDeg)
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
