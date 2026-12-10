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
	"path"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"time"
)

type ServerConfig struct {
	ListenAddr           string
	DatabasePath         string
	StaticDir            string
	MaxBodyBytes         int64
	RateLimitMax         int
	RateLimitWindow      time.Duration
	TrustProxy           bool
	HashSalt             string
	DiscordClientID      string
	DiscordClientSecret  string
	PublicBaseURL        string
	RequireAuthForUpload bool
}

type App struct {
	cfg         ServerConfig
	store       *Store
	limiter     *RateLimiter
	readLimiter *RateLimiter
	authLimiter *RateLimiter
}

func loadConfig() ServerConfig {
	salt := os.Getenv("IP_HASH_SALT")
	if salt == "" {
		var b [16]byte
		_, _ = rand.Read(b[:])
		salt = hex.EncodeToString(b[:])
	}
	return ServerConfig{
		ListenAddr:           envOr("LISTEN_ADDR", ":8080"),
		DatabasePath:         envOr("DATABASE_PATH", "/data/vr_fov.db"),
		StaticDir:            envOr("STATIC_DIR", "/srv/frontend"),
		MaxBodyBytes:         envInt64("MAX_BODY_BYTES", 8192),
		RateLimitMax:         int(envInt64("RATE_LIMIT_MAX", 10)),
		RateLimitWindow:      time.Duration(envInt64("RATE_LIMIT_WINDOW_SEC", 3600)) * time.Second,
		TrustProxy:           strings.EqualFold(os.Getenv("TRUST_PROXY"), "true"),
		HashSalt:             salt,
		DiscordClientID:      strings.TrimSpace(os.Getenv("DISCORD_CLIENT_ID")),
		DiscordClientSecret:  strings.TrimSpace(os.Getenv("DISCORD_CLIENT_SECRET")),
		PublicBaseURL:        strings.TrimSpace(os.Getenv("PUBLIC_BASE_URL")),
		RequireAuthForUpload: strings.EqualFold(os.Getenv("REQUIRE_AUTH_FOR_UPLOAD"), "true"),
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
	// Link-only access: no public GET /api/fov listing endpoint is exposed.
	mux.HandleFunc("GET /api/fov/{id}", a.handleGetFOV)
	mux.HandleFunc("DELETE /api/fov/{id}", a.handleDeleteFOV)

	// Discord OAuth2 & owner management routes.
	mux.HandleFunc("GET /auth/discord/login", a.handleDiscordLogin)
	mux.HandleFunc("GET /auth/discord/callback", a.handleDiscordCallback)
	mux.HandleFunc("POST /auth/logout", a.handleLogout)
	mux.HandleFunc("GET /api/me", a.handleMe)
	mux.HandleFunc("GET /api/me/submissions", a.handleMySubmissions)
	mux.HandleFunc("POST /api/me/token", a.handleRotateToken)
	mux.HandleFunc("DELETE /api/me/token", a.handleRevokeToken)

	if a.cfg.StaticDir != "" {
		if info, err := os.Stat(a.cfg.StaticDir); err == nil && info.IsDir() {
			mux.Handle("/", safeStaticHandler(a.cfg.StaticDir))
		}
	}

	return securityHeaders(mux)
}

// safeStaticHandler serves static files while blocking dotfiles and directory listings.
func safeStaticHandler(rootDir string) http.Handler {
	fs := http.FileServer(http.Dir(rootDir))
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		clean := path.Clean("/" + r.URL.Path)
		for _, seg := range strings.Split(clean, "/") {
			if strings.HasPrefix(seg, ".") {
				http.NotFound(w, r)
				return
			}
		}
		target := filepath.Join(rootDir, filepath.FromSlash(clean))
		if info, err := os.Stat(target); err == nil && info.IsDir() {
			if _, err := os.Stat(filepath.Join(target, "index.html")); err != nil {
				http.NotFound(w, r)
				return
			}
		}
		fs.ServeHTTP(w, r)
	})
}

func securityHeaders(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		h := w.Header()
		h.Set("X-Content-Type-Options", "nosniff")
		h.Set("X-Frame-Options", "DENY")
		h.Set("Referrer-Policy", "no-referrer")
		h.Set("Cross-Origin-Opener-Policy", "same-origin")
		h.Set("Permissions-Policy", "camera=(), microphone=(), geolocation=()")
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

	// Link upload to Discord owner when a valid Bearer upload token is supplied.
	ownerDiscordID := ""
	if authHeader := strings.TrimSpace(r.Header.Get("Authorization")); authHeader != "" {
		token, hasBearer := strings.CutPrefix(authHeader, "Bearer ")
		token = strings.TrimSpace(token)
		if !hasBearer || token == "" {
			writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "invalid Authorization header"})
			return
		}
		ownerID, err := a.store.ResolveAPIToken(ctx, token)
		if err != nil {
			writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "invalid or revoked upload token"})
			return
		}
		ownerDiscordID = ownerID
	} else if a.cfg.RequireAuthForUpload {
		writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "upload token required"})
		return
	}

	submitterHash := a.hashIP(clientIP)
	// Scope Idempotency-Key per owner (or anonymous submitter hash) so another client cannot
	// collide on a predictable key to discover someone else's unlisted capability ID.
	scopedKey := "a:" + submitterHash + ":" + idempotencyKey
	if ownerDiscordID != "" {
		scopedKey = "u:" + ownerDiscordID + ":" + idempotencyKey
	}

	id, created, err := a.store.InsertSubmission(ctx, scopedKey, ownerDiscordID, validated, submitterHash)
	if err != nil {
		log.Printf("insert error: %v", err)
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to store submission"})
		return
	}

	status := http.StatusCreated
	if !created {
		status = http.StatusOK
	}
	w.Header().Set("X-Robots-Tag", "noindex, nofollow")
	writeJSON(w, status, map[string]string{
		"id":  id,
		"url": "/?id=" + id,
	})
}

func (a *App) handleGetFOV(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("X-Robots-Tag", "noindex, nofollow")
	if a.readLimiter != nil {
		if allowed, retryAfter := a.readLimiter.Allow(a.clientIP(r), time.Now()); !allowed {
			w.Header().Set("Retry-After", strconv.Itoa(int(retryAfter.Seconds())))
			writeJSON(w, http.StatusTooManyRequests, map[string]string{"error": "rate limit exceeded"})
			return
		}
	}

	rawID := r.PathValue("id")
	id, ok := SanitizeIdempotencyKey(rawID)
	if !ok || !strings.HasPrefix(id, "fov_") || len(id) < 16 {
		writeJSON(w, http.StatusNotFound, map[string]string{"error": "not found"})
		return
	}

	ctx, cancel := context.WithTimeout(r.Context(), 5*time.Second)
	defer cancel()

	record, err := a.store.GetSubmissionByID(ctx, id)
	if err != nil {
		if errors.Is(err, ErrNotFound) {
			writeJSON(w, http.StatusNotFound, map[string]string{"error": "not found"})
			return
		}
		log.Printf("get submission error: %v", err)
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to load submission"})
		return
	}
	writeJSON(w, http.StatusOK, record)
}

func (a *App) clientIP(r *http.Request) string {
	if a.cfg.TrustProxy {
		// Cloudflare sets CF-Connecting-IP on every proxied request, and the
		// origin firewall restricts 80/443 to Cloudflare IP ranges, so any
		// request reaching this server arrived via Cloudflare and
		// CF-Connecting-IP carries the real visitor address.
		if cf := strings.TrimSpace(r.Header.Get("CF-Connecting-IP")); cf != "" {
			if parsed := net.ParseIP(cf); parsed != nil {
				return cf
			}
		}
		// Without a Cloudflare hop (bundled Caddy or Traefik used directly),
		// fall back to the right-most valid X-Forwarded-For entry: each proxy
		// appends the true peer IP, so the right-most entry is the address our
		// direct hop saw. Never trust client-supplied leftmost entries, and
		// never trust X-Real-IP: Traefik passes it through untouched, so
		// clients can spoof it. (Caddy overwrites X-Real-IP with the peer IP,
		// but the XFF path yields the same value there.)
		if xff := strings.TrimSpace(r.Header.Get("X-Forwarded-For")); xff != "" {
			parts := strings.Split(xff, ",")
			for i := len(parts) - 1; i >= 0; i-- {
				if candidate := strings.TrimSpace(parts[i]); net.ParseIP(candidate) != nil {
					return candidate
				}
			}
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
	w.Header().Set("Cache-Control", "private, no-store")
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
		cfg:         cfg,
		store:       store,
		limiter:     NewRateLimiter(cfg.RateLimitMax, cfg.RateLimitWindow),
		readLimiter: NewRateLimiter(60, time.Minute),
		authLimiter: NewRateLimiter(20, time.Minute),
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
