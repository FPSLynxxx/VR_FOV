package main

import (
	"context"
	"crypto/rand"
	"crypto/subtle"
	"encoding/base64"
	"encoding/json"
	"errors"
	"io"
	"log"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"
)

const (
	sessionCookieName = "vr_fov_session"
	oauthStateCookie  = "vr_fov_oauth_state"
	sessionTTL        = 30 * 24 * time.Hour
	oauthStateTTL     = 10 * time.Minute
)

func generateRandomToken(numBytes int) (string, error) {
	b := make([]byte, numBytes)
	if _, err := rand.Read(b); err != nil {
		return "", err
	}
	return base64.RawURLEncoding.EncodeToString(b), nil
}

func (a *App) discordConfigured() bool {
	return a.cfg.DiscordClientID != "" && a.cfg.DiscordClientSecret != "" && a.cfg.PublicBaseURL != ""
}

func (a *App) isHTTPS(r *http.Request) bool {
	if strings.HasPrefix(strings.ToLower(a.cfg.PublicBaseURL), "https://") {
		return true
	}
	if r.TLS != nil {
		return true
	}
	return a.cfg.TrustProxy && strings.EqualFold(r.Header.Get("X-Forwarded-Proto"), "https")
}

// sameOriginCheck defends cookie-authenticated mutating endpoints against CSRF (fail-closed).
func sameOriginCheck(r *http.Request) bool {
	if sfs := strings.ToLower(strings.TrimSpace(r.Header.Get("Sec-Fetch-Site"))); sfs != "" {
		return sfs == "same-origin" || sfs == "none"
	}
	if origin := strings.TrimSpace(r.Header.Get("Origin")); origin != "" {
		u, err := url.Parse(origin)
		if err != nil {
			return false
		}
		return strings.EqualFold(u.Host, r.Host)
	}
	return false
}

func (a *App) allowAuthRequest(w http.ResponseWriter, r *http.Request) bool {
	if a.authLimiter == nil {
		return true
	}
	if allowed, retryAfter := a.authLimiter.Allow(a.clientIP(r), time.Now()); !allowed {
		w.Header().Set("Retry-After", strconv.Itoa(int(retryAfter.Seconds())))
		writeJSON(w, http.StatusTooManyRequests, map[string]string{"error": "rate limit exceeded"})
		return false
	}
	return true
}

func isDiscordSnowflake(s string) bool {
	if len(s) < 15 || len(s) > 25 {
		return false
	}
	for i := 0; i < len(s); i++ {
		if s[i] < '0' || s[i] > '9' {
			return false
		}
	}
	return true
}

func sanitizeUsername(raw string) string {
	var b strings.Builder
	count := 0
	for _, r := range strings.TrimSpace(raw) {
		if r < 0x20 || r == 0x7f {
			continue
		}
		b.WriteRune(r)
		count++
		if count >= 64 {
			break
		}
	}
	out := strings.TrimSpace(b.String())
	if out == "" {
		return "Discord User"
	}
	return out
}

func noRedirectHTTPClient() *http.Client {
	return &http.Client{
		Timeout: 8 * time.Second,
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}
}

func (a *App) currentSessionUser(r *http.Request) (SessionUser, string, bool) {
	cookie, err := r.Cookie(sessionCookieName)
	if err != nil || strings.TrimSpace(cookie.Value) == "" {
		return SessionUser{}, "", false
	}
	ctx, cancel := context.WithTimeout(r.Context(), 3*time.Second)
	defer cancel()
	user, err := a.store.GetSession(ctx, cookie.Value)
	if err != nil {
		return SessionUser{}, "", false
	}
	return user, cookie.Value, true
}

func (a *App) handleDiscordLogin(w http.ResponseWriter, r *http.Request) {
	if !a.allowAuthRequest(w, r) {
		return
	}
	if !a.discordConfigured() {
		writeJSON(w, http.StatusServiceUnavailable, map[string]string{"error": "Discord login is not configured"})
		return
	}
	state, err := generateRandomToken(24)
	if err != nil {
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to start login"})
		return
	}

	http.SetCookie(w, &http.Cookie{
		Name:     oauthStateCookie,
		Value:    state,
		Path:     "/auth/discord/callback",
		MaxAge:   int(oauthStateTTL.Seconds()),
		HttpOnly: true,
		Secure:   a.isHTTPS(r),
		SameSite: http.SameSiteLaxMode,
	})

	redirectURI := strings.TrimRight(a.cfg.PublicBaseURL, "/") + "/auth/discord/callback"
	params := url.Values{}
	params.Set("client_id", a.cfg.DiscordClientID)
	params.Set("redirect_uri", redirectURI)
	params.Set("response_type", "code")
	params.Set("scope", "identify")
	params.Set("state", state)

	http.Redirect(w, r, "https://discord.com/oauth2/authorize?"+params.Encode(), http.StatusFound)
}

func (a *App) handleDiscordCallback(w http.ResponseWriter, r *http.Request) {
	if !a.allowAuthRequest(w, r) {
		return
	}
	if !a.discordConfigured() {
		writeJSON(w, http.StatusServiceUnavailable, map[string]string{"error": "Discord login is not configured"})
		return
	}

	stateCookie, err := r.Cookie(oauthStateCookie)
	// Always expire the one-time state cookie immediately.
	http.SetCookie(w, &http.Cookie{
		Name:     oauthStateCookie,
		Value:    "",
		Path:     "/auth/discord/callback",
		MaxAge:   -1,
		HttpOnly: true,
		Secure:   a.isHTTPS(r),
		SameSite: http.SameSiteLaxMode,
	})

	gotState := r.URL.Query().Get("state")
	code := r.URL.Query().Get("code")
	if err != nil || gotState == "" || code == "" ||
		subtle.ConstantTimeCompare([]byte(stateCookie.Value), []byte(gotState)) != 1 {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid OAuth state or code"})
		return
	}

	ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second)
	defer cancel()

	accessToken, err := a.exchangeDiscordCode(ctx, code)
	if err != nil {
		log.Printf("discord token exchange error: %v", err)
		writeJSON(w, http.StatusBadGateway, map[string]string{"error": "Discord authentication failed"})
		return
	}

	user, err := fetchDiscordUser(ctx, accessToken)
	if err != nil {
		log.Printf("discord user fetch error: %v", err)
		writeJSON(w, http.StatusBadGateway, map[string]string{"error": "failed to fetch Discord profile"})
		return
	}

	rawSession, err := generateRandomToken(32)
	if err != nil {
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to create session"})
		return
	}
	if err := a.store.CreateSession(ctx, rawSession, user, sessionTTL); err != nil {
		log.Printf("create session error: %v", err)
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to store session"})
		return
	}

	http.SetCookie(w, &http.Cookie{
		Name:     sessionCookieName,
		Value:    rawSession,
		Path:     "/",
		MaxAge:   int(sessionTTL.Seconds()),
		HttpOnly: true,
		Secure:   a.isHTTPS(r),
		SameSite: http.SameSiteLaxMode,
	})
	http.Redirect(w, r, "/", http.StatusFound)
}

func (a *App) exchangeDiscordCode(ctx context.Context, code string) (string, error) {
	redirectURI := strings.TrimRight(a.cfg.PublicBaseURL, "/") + "/auth/discord/callback"
	form := url.Values{}
	form.Set("client_id", a.cfg.DiscordClientID)
	form.Set("client_secret", a.cfg.DiscordClientSecret)
	form.Set("grant_type", "authorization_code")
	form.Set("code", code)
	form.Set("redirect_uri", redirectURI)

	req, err := http.NewRequestWithContext(ctx, http.MethodPost, "https://discord.com/api/oauth2/token", strings.NewReader(form.Encode()))
	if err != nil {
		return "", err
	}
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	req.Header.Set("Accept", "application/json")

	client := noRedirectHTTPClient()
	resp, err := client.Do(req)
	if err != nil {
		return "", err
	}
	defer resp.Body.Close()

	if resp.StatusCode != http.StatusOK {
		return "", errors.New("discord token endpoint returned non-200")
	}
	var body struct {
		AccessToken string `json:"access_token"`
	}
	if err := json.NewDecoder(io.LimitReader(resp.Body, 16*1024)).Decode(&body); err != nil {
		return "", err
	}
	if body.AccessToken == "" {
		return "", errors.New("empty discord access_token")
	}
	return body.AccessToken, nil
}

func fetchDiscordUser(ctx context.Context, accessToken string) (SessionUser, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, "https://discord.com/api/v10/users/@me", nil)
	if err != nil {
		return SessionUser{}, err
	}
	req.Header.Set("Authorization", "Bearer "+accessToken)
	req.Header.Set("Accept", "application/json")

	client := noRedirectHTTPClient()
	resp, err := client.Do(req)
	if err != nil {
		return SessionUser{}, err
	}
	defer resp.Body.Close()

	if resp.StatusCode != http.StatusOK {
		return SessionUser{}, errors.New("discord users/@me returned non-200")
	}
	var body struct {
		ID         string `json:"id"`
		Username   string `json:"username"`
		GlobalName string `json:"global_name"`
	}
	if err := json.NewDecoder(io.LimitReader(resp.Body, 16*1024)).Decode(&body); err != nil {
		return SessionUser{}, err
	}
	if !isDiscordSnowflake(body.ID) {
		return SessionUser{}, errors.New("invalid discord user id")
	}
	name := strings.TrimSpace(body.GlobalName)
	if name == "" {
		name = strings.TrimSpace(body.Username)
	}
	return SessionUser{DiscordID: body.ID, Username: sanitizeUsername(name)}, nil
}

func (a *App) handleLogout(w http.ResponseWriter, r *http.Request) {
	if !a.allowAuthRequest(w, r) {
		return
	}
	if !sameOriginCheck(r) {
		writeJSON(w, http.StatusForbidden, map[string]string{"error": "cross-site request blocked"})
		return
	}
	if _, rawToken, ok := a.currentSessionUser(r); ok {
		ctx, cancel := context.WithTimeout(r.Context(), 3*time.Second)
		defer cancel()
		_ = a.store.DeleteSession(ctx, rawToken)
	}
	http.SetCookie(w, &http.Cookie{
		Name:     sessionCookieName,
		Value:    "",
		Path:     "/",
		MaxAge:   -1,
		HttpOnly: true,
		Secure:   a.isHTTPS(r),
		SameSite: http.SameSiteLaxMode,
	})
	w.WriteHeader(http.StatusNoContent)
}

func (a *App) handleMe(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("X-Robots-Tag", "noindex, nofollow")
	user, _, ok := a.currentSessionUser(r)
	if !ok {
		writeJSON(w, http.StatusOK, map[string]any{
			"discordEnabled": a.discordConfigured(),
			"authenticated":  false,
		})
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 3*time.Second)
	defer cancel()
	hasToken, _ := a.store.HasAPIToken(ctx, user.DiscordID)
	writeJSON(w, http.StatusOK, map[string]any{
		"discordEnabled": a.discordConfigured(),
		"authenticated":  true,
		"user":           user,
		"hasUploadToken": hasToken,
	})
}

func (a *App) handleMySubmissions(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("X-Robots-Tag", "noindex, nofollow")
	if !a.allowAuthRequest(w, r) {
		return
	}
	user, _, ok := a.currentSessionUser(r)
	if !ok {
		writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "sign in with Discord required"})
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 5*time.Second)
	defer cancel()
	items, err := a.store.ListOwnedSubmissions(ctx, user.DiscordID, 200)
	if err != nil {
		log.Printf("list owned submissions error: %v", err)
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to load uploads"})
		return
	}
	writeJSON(w, http.StatusOK, items)
}

func (a *App) handleDeleteFOV(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("X-Robots-Tag", "noindex, nofollow")
	if !a.allowAuthRequest(w, r) {
		return
	}
	if !sameOriginCheck(r) {
		writeJSON(w, http.StatusForbidden, map[string]string{"error": "cross-site request blocked"})
		return
	}
	user, _, ok := a.currentSessionUser(r)
	if !ok {
		writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "sign in with Discord required"})
		return
	}
	id, valid := SanitizeIdempotencyKey(r.PathValue("id"))
	if !valid || !strings.HasPrefix(id, "fov_") || len(id) < 16 {
		writeJSON(w, http.StatusNotFound, map[string]string{"error": "not found"})
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 5*time.Second)
	defer cancel()
	if err := a.store.DeleteOwnedSubmission(ctx, id, user.DiscordID); err != nil {
		if errors.Is(err, ErrNotFound) {
			writeJSON(w, http.StatusNotFound, map[string]string{"error": "not found"})
			return
		}
		log.Printf("delete submission error: %v", err)
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to delete submission"})
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (a *App) handleRotateToken(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("X-Robots-Tag", "noindex, nofollow")
	if !a.allowAuthRequest(w, r) {
		return
	}
	if !sameOriginCheck(r) {
		writeJSON(w, http.StatusForbidden, map[string]string{"error": "cross-site request blocked"})
		return
	}
	user, _, ok := a.currentSessionUser(r)
	if !ok {
		writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "sign in with Discord required"})
		return
	}
	secret, err := generateRandomToken(32)
	if err != nil {
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to generate token"})
		return
	}
	token := "vrfov_" + secret
	ctx, cancel := context.WithTimeout(r.Context(), 5*time.Second)
	defer cancel()
	if err := a.store.UpsertAPIToken(ctx, user.DiscordID, token); err != nil {
		log.Printf("upsert token error: %v", err)
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to save token"})
		return
	}
	writeJSON(w, http.StatusOK, map[string]string{"token": token})
}

func (a *App) handleRevokeToken(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("X-Robots-Tag", "noindex, nofollow")
	if !a.allowAuthRequest(w, r) {
		return
	}
	if !sameOriginCheck(r) {
		writeJSON(w, http.StatusForbidden, map[string]string{"error": "cross-site request blocked"})
		return
	}
	user, _, ok := a.currentSessionUser(r)
	if !ok {
		writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "sign in with Discord required"})
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 5*time.Second)
	defer cancel()
	if err := a.store.DeleteAPIToken(ctx, user.DiscordID); err != nil {
		log.Printf("delete token error: %v", err)
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "failed to revoke token"})
		return
	}
	w.WriteHeader(http.StatusNoContent)
}
