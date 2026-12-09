package main

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"os/signal"
	"strconv"
	"strings"
	"syscall"
	"time"
)

type ServerConfig struct {
	ListenAddr       string
	DatabasePath     string
	StaticDir        string
	MaxBodyBytes     int64
	RateLimitMax     int
	RateLimitWindow  time.Duration
	TrustProxy       bool
	HashSalt         string
}

type App struct {
	cfg     ServerConfig
	store   *Store
	limiter *RateLimiter
}

func loadConfig() ServerConfig {
	salt := os.Getenv("IP_HASH_SALT")
	if salt == "" {
		var b [16]byte
		_, _ = rand.Read(b[:])
		salt = hex.EncodeToString(b[:])
	}
	return ServerConfig{
		ListenAddr:      envOr("LISTEN_ADDR", ":8080"),
		DatabasePath:    envOr("DATABASE_PATH", "/data/vr_fov.db"),
		StaticDir:       envOr("STATIC_DIR", "/srv/frontend"),
		MaxBodyBytes:    envInt64("MAX_BODY_BYTES", 8192),
		RateLimitMax:    int(envInt64("RATE_LIMIT_MAX", 10)),
		RateLimitWindow: time.Duration(envInt64("RATE_LIMIT_WINDOW_SEC", 3600)) * time.Second,
		TrustProxy:      strings.EqualFold(os.Getenv("TRUST_PROXY"), "true"),
		HashSalt:        salt,
	}
}

func envOr(key, fallback string) string {
	if v := strings.TrimSpace(os.Getenv(key)); v != "" {
		return v
	}
	return fallback
}

func envInt64(key string, fallback int64) int64 {
	if v := strings.TrimSpace(os.Getenv(key)); v != "" {
		if n, err := strconv.ParseInt(v, 10, 64); err == nil && n > 0 {
			return n
		}
	}
	return fallback
}

func (a *App) routes() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/health", a.handleHealth)
	mux.HandleFunc("POST /api/fov", a.handleSubmitFOV)
	mux.HandleFunc("GET /api/fov", a.handleListFOV)

	if a.cfg.StaticDir != "" {
		if info, err := os.Stat(a.cfg.StaticDir); err == nil && info.IsDir() {
			mux.Handle("/", http.FileServer(http.Dir(a.cfg.StaticDir)))
		}
	}

	return securityHeaders(mux)
}

func securityHeaders(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		h := w.Header()
		h.Set("X-Content-Type-Options", "nosniff")
		h.Set("X-Frame-Options", "DENY")
		h.Set("Referrer-Policy", "no-referrer")
		h.Set("Content-Security-Policy", "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'")
		next.ServeHTTP(w, r)
	})
}

func (a *App) handleHealth(w http.ResponseWriter, r *http.Request) {
	ctx, cancel := context.WithTimeout(r.Context(), 2*time.Second)
	defer cancel()
	if err := a.store.Ping(ctx); err != nil {
		writeJSON(w, http.StatusServiceUnavailable, map[string]string{"status": "unhealthy"})
		return
	}
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func (a *App) handleSubmitFOV(w http.ResponseWriter, r *http.Request) {
	clientIP := a.clientIP(r)
	if allowed, retryAfter := a.limiter.Allow(clientIP, time.Now()); !allowed {
		w.Header().Set("Retry-After", strconv.Itoa(int(retryAfter.Seconds())))
		writeJSON(w, http.StatusTooManyRequests, map[string]string{"error": "rate limit exceeded"})
		return
	}

	ct := strings.ToLower(strings.TrimSpace(r.Header.Get("Content-Type")))
	if ct != "" && !strings.HasPrefix(ct, "application/json") {
		writeJSON(w, http.StatusUnsupportedMediaType, map[string]string{"error": "Content-Type must be application/json"})
		return
	}

	r.Body = http.MaxBytesReader(w, r.Body, a.cfg.MaxBodyBytes)
	bodyBytes, err := io.ReadAll(r.Body)
	if err != nil {
		var maxErr *http.MaxBytesError
		if errors.As(err, &maxErr) {
			writeJSON(w, http.StatusRequestEntityTooLarge, map[string]string{"error": "payload too large"})
			return
		}
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "failed to read request body"})
		return
	}

	var payloads []Payload
	dec := json.NewDecoder(strings.NewReader(string(bodyBytes)))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&payloads); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid JSON payload"})
		return
	}
	if err := dec.Decode(&struct{}{}); err != io.EOF {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "unexpected trailing JSON data"})
		return
	}

	validated, err := ValidatePayloads(payloads)
	if err != nil {
		writeJSON(w, http.StatusUnprocessableEntity, map[string]string{"error": err.Error()})
		return
	}

	idempotencyKey, ok := SanitizeIdempotencyKey(r.Header.Get("Idempotency-Key"))
	if !ok {
		sum := sha256.Sum256(bodyBytes)
		idempotencyKey = "sha256:" + hex.EncodeToString(sum[:16])
	}

	ctx, cancel := context.WithTimeout(r.Context(), 5*time.Second)
	defer cancel()

	id, created, err := a.store.InsertSubmission(ctx, idempotencyKey, validated, a.hashIP(clientIP))
	if err != nil {
		log.Printf("insert error: %v", err)
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to store submission"})
		return
	}

	status := http.StatusCreated
	if !created {
		status = http.StatusOK
	}
	writeJSON(w, status, map[string]string{"id": id})
}

func (a *App) handleListFOV(w http.ResponseWriter, r *http.Request) {
	q := r.URL.Query()
	model := strings.TrimSpace(q.Get("model"))
	gaze := strings.TrimSpace(q.Get("gaze"))
	limit := 50
	if rawLimit := strings.TrimSpace(q.Get("limit")); rawLimit != "" {
		if parsed, err := strconv.Atoi(rawLimit); err == nil {
			limit = parsed
		}
	}

	ctx, cancel := context.WithTimeout(r.Context(), 5*time.Second)
	defer cancel()

	items, err := a.store.ListSubmissions(ctx, model, gaze, limit)
	if err != nil {
		log.Printf("list error: %v", err)
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to query submissions"})
		return
	}
	writeJSON(w, http.StatusOK, items)
}

func (a *App) clientIP(r *http.Request) string {
	if a.cfg.TrustProxy {
		if xff := strings.TrimSpace(r.Header.Get("X-Forwarded-For")); xff != "" {
			// Caddy appends the immediate client IP; take the first entry if behind single trusted proxy.
			parts := strings.Split(xff, ",")
			if candidate := strings.TrimSpace(parts[0]); net.ParseIP(candidate) != nil {
				return candidate
			}
		}
		if xri := strings.TrimSpace(r.Header.Get("X-Real-IP")); net.ParseIP(xri) != nil {
			return xri
		}
	}
	host, _, err := net.SplitHostPort(r.RemoteAddr)
	if err == nil && host != "" {
		return host
	}
	return r.RemoteAddr
}

func (a *App) hashIP(ip string) string {
	day := time.Now().UTC().Format("2006-01-02")
	sum := sha256.Sum256([]byte(a.cfg.HashSalt + "|" + day + "|" + ip))
	return hex.EncodeToString(sum[:16])
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func main() {
	cfg := loadConfig()
	store, err := OpenStore(cfg.DatabasePath)
	if err != nil {
		log.Fatalf("database init failed: %v", err)
	}
	defer func() {
		if err := store.Close(); err != nil {
			log.Printf("database close error: %v", err)
		}
	}()

	app := &App{
		cfg:     cfg,
		store:   store,
		limiter: NewRateLimiter(cfg.RateLimitMax, cfg.RateLimitWindow),
	}

	srv := &http.Server{
		Addr:              cfg.ListenAddr,
		Handler:           app.routes(),
		ReadHeaderTimeout: 5 * time.Second,
		ReadTimeout:       10 * time.Second,
		WriteTimeout:      15 * time.Second,
		IdleTimeout:       60 * time.Second,
		MaxHeaderBytes:    16 * 1024,
	}

	errCh := make(chan error, 1)
	go func() {
		log.Printf("vr-fov-server listening on %s (db=%s)", cfg.ListenAddr, cfg.DatabasePath)
		if err := srv.ListenAndServe(); err != nil && !errors.Is(err, http.ErrServerClosed) {
			errCh <- err
		}
	}()

	stop := make(chan os.Signal, 1)
	signal.Notify(stop, syscall.SIGINT, syscall.SIGTERM)

	select {
	case err := <-errCh:
		log.Fatalf("server error: %v", err)
	case sig := <-stop:
		log.Printf("received %s, shutting down gracefully...", sig)
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		if err := srv.Shutdown(ctx); err != nil {
			log.Printf("shutdown error: %v", err)
		}
	}
}
