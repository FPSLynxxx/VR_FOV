package main

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	_ "modernc.org/sqlite"
)

var ErrNotFound = errors.New("not found")

type Store struct {
	db *sql.DB
}

// SharedRecord matches the frontend viewer's FovRecord JSON format so a link-only
// GET /api/fov/{id} response can be rendered directly without exposing PII or internal keys.
type SharedRecord struct {
	ID             string              `json:"id"`
	CreatedAt      string              `json:"createdAt"`
	Payloads       []Payload           `json:"payloads"`
	StereoOverlap  StereoOverlapJSON   `json:"stereoOverlap"`
	SphereCoverage SphereCoverageJSON  `json:"sphereCoverage"`
	Notes          string              `json:"notes"`
	Submission     SubmissionStateJSON `json:"submission"`
}

type StereoOverlapJSON struct {
	Degrees int     `json:"degrees"`
	Percent float64 `json:"percent"`
}

type SphereCoverageJSON struct {
	Left  float64 `json:"left"`
	Right float64 `json:"right"`
	Both  float64 `json:"both"`
}

type SubmissionStateJSON struct {
	Status string `json:"status"`
}

// OwnedSubmission is returned only to the authenticated Discord owner on GET /api/me/submissions.
type OwnedSubmission struct {
	ID            string `json:"id"`
	URL           string `json:"url"`
	Model         string `json:"model"`
	Gaze          string `json:"gaze"`
	Points        int    `json:"points"`
	HorizontalDeg int    `json:"horizontalDeg"`
	VerticalDeg   int    `json:"verticalDeg"`
	CreatedAt     string `json:"createdAt"`
}

type SessionUser struct {
	DiscordID string `json:"id"`
	Username  string `json:"username"`
}

// Compact schema:
// - submissions stores left+right angles in a fixed 32-byte BLOB (`both` derived on read).
// - owner_discord_id links uploads to a Discord user when submitted with a personal upload token.
// - sessions & api_tokens store only SHA-256 hashes of bearer/cookie tokens (never plaintext).
const schemaSQL = `
CREATE TABLE IF NOT EXISTS submissions (
	id               TEXT PRIMARY KEY,
	idempotency_key  TEXT NOT NULL UNIQUE,
	owner_discord_id TEXT NOT NULL DEFAULT '',
	model            TEXT NOT NULL CHECK (length(model) BETWEEN 1 AND 128),
	family           TEXT NOT NULL CHECK (length(family) <= 64),
	gaze             INTEGER NOT NULL CHECK (gaze IN (0, 1)),
	points           INTEGER NOT NULL CHECK (points IN (4, 8, 16)),
	ipd              INTEGER NOT NULL CHECK (ipd BETWEEN 0 AND 12000),
	zoom             INTEGER NOT NULL CHECK (zoom BETWEEN 1 AND 10000),
	angles_blob      BLOB NOT NULL CHECK (length(angles_blob) = 32),
	submitter_hash   TEXT NOT NULL,
	created_at       TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
) WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS idx_submissions_owner ON submissions (owner_discord_id, created_at DESC)
	WHERE owner_discord_id != '';

CREATE TABLE IF NOT EXISTS sessions (
	token_hash  TEXT PRIMARY KEY,
	discord_id  TEXT NOT NULL,
	username    TEXT NOT NULL,
	expires_at  INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS api_tokens (
	discord_id  TEXT PRIMARY KEY,
	token_hash  TEXT NOT NULL UNIQUE,
	created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
) WITHOUT ROWID;
`

func hashSecret(raw string) string {
	sum := sha256.Sum256([]byte(raw))
	return hex.EncodeToString(sum[:])
}

func OpenStore(dbPath string) (*Store, error) {
	if dbPath != ":memory:" {
		if dir := filepath.Dir(dbPath); dir != "" && dir != "." {
			if err := os.MkdirAll(dir, 0o750); err != nil {
				return nil, fmt.Errorf("create db dir: %w", err)
			}
		}
	}

	dsn := dbPath
	if strings.Contains(dsn, "?") {
		dsn += "&"
	} else {
		dsn += "?"
	}
	dsn += "_pragma=journal_mode(WAL)&_pragma=busy_timeout(5000)&_pragma=foreign_keys(ON)&_pragma=synchronous(NORMAL)"

	db, err := sql.Open("sqlite", dsn)
	if err != nil {
		return nil, fmt.Errorf("open sqlite: %w", err)
	}
	db.SetMaxOpenConns(1)
	db.SetMaxIdleConns(1)

	if err := db.Ping(); err != nil {
		_ = db.Close()
		return nil, fmt.Errorf("ping sqlite: %w", err)
	}
	if _, err := db.Exec(schemaSQL); err != nil {
		_ = db.Close()
		return nil, fmt.Errorf("init schema: %w", err)
	}
	if dbPath != ":memory:" {
		_ = os.Chmod(dbPath, 0o600)
	}
	return &Store{db: db}, nil
}

func (s *Store) Close() error {
	return s.db.Close()
}

func (s *Store) Ping(ctx context.Context) error {
	return s.db.PingContext(ctx)
}

func encodeGaze(gaze string) int {
	if gaze == "follow" {
		return 1
	}
	return 0
}

func decodeGaze(v int) string {
	if v == 1 {
		return "follow"
	}
	return "fixed"
}

// InsertSubmission stores a validated submission compactly and idempotently.
func (s *Store) InsertSubmission(
	ctx context.Context,
	idempotencyKey string,
	ownerDiscordID string,
	sub ValidatedSubmission,
	submitterHash string,
) (string, bool, error) {
	id, err := newSubmissionID()
	if err != nil {
		return "", false, fmt.Errorf("generate id: %w", err)
	}

	res, err := s.db.ExecContext(ctx, `
		INSERT INTO submissions (
			id, idempotency_key, owner_discord_id, model, family, gaze, points, ipd, zoom,
			angles_blob, submitter_hash
		) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
		ON CONFLICT(idempotency_key) DO NOTHING
	`,
		id,
		idempotencyKey,
		ownerDiscordID,
		sub.Model,
		sub.Family,
		encodeGaze(sub.Gaze),
		sub.Points,
		sub.IPD,
		sub.Zoom,
		sub.AnglesBlob[:],
		submitterHash,
	)
	if err != nil {
		return "", false, fmt.Errorf("insert submission: %w", err)
	}

	affected, err := res.RowsAffected()
	if err == nil && affected == 1 {
		return id, true, nil
	}

	var existingID string
	err = s.db.QueryRowContext(
		ctx,
		`SELECT id FROM submissions WHERE idempotency_key = ?`,
		idempotencyKey,
	).Scan(&existingID)
	if err != nil {
		if errors.Is(err, sql.ErrNoRows) {
			return "", false, errors.New("idempotency lookup failed")
		}
		return "", false, fmt.Errorf("lookup existing submission: %w", err)
	}
	return existingID, false, nil
}

// GetSubmissionByID fetches a single submission by its unguessable capability ID.
func (s *Store) GetSubmissionByID(ctx context.Context, id string) (SharedRecord, error) {
	var zero SharedRecord
	var model, family, createdAt string
	var gazeInt, points, ipd, zoom int
	var blob []byte

	err := s.db.QueryRowContext(ctx, `
		SELECT model, family, gaze, points, ipd, zoom, angles_blob, created_at
		FROM submissions
		WHERE id = ?
	`, id).Scan(&model, &family, &gazeInt, &points, &ipd, &zoom, &blob, &createdAt)
	if err != nil {
		if errors.Is(err, sql.ErrNoRows) {
			return zero, ErrNotFound
		}
		return zero, fmt.Errorf("query submission: %w", err)
	}

	gaze := decodeGaze(gazeInt)
	payloads, left, right, both, err := ReconstructPayloads(blob, model, family, gaze, points, ipd, zoom)
	if err != nil {
		return zero, err
	}
	overlapDeg, overlapPct := computeStereoOverlap(left, right)

	return SharedRecord{
		ID:        id,
		CreatedAt: createdAt,
		Payloads:  payloads,
		StereoOverlap: StereoOverlapJSON{
			Degrees: overlapDeg,
			Percent: overlapPct,
		},
		SphereCoverage: SphereCoverageJSON{
			Left:  computeSphereCoverage(left),
			Right: computeSphereCoverage(right),
			Both:  computeSphereCoverage(both),
		},
		Notes:      "",
		Submission: SubmissionStateJSON{Status: "submitted"},
	}, nil
}

// ListOwnedSubmissions returns only the submissions owned by `ownerDiscordID`.
func (s *Store) ListOwnedSubmissions(ctx context.Context, ownerDiscordID string, limit int) ([]OwnedSubmission, error) {
	if ownerDiscordID == "" {
		return []OwnedSubmission{}, nil
	}
	if limit <= 0 || limit > 200 {
		limit = 100
	}
	rows, err := s.db.QueryContext(ctx, `
		SELECT id, model, gaze, points, angles_blob, created_at
		FROM submissions
		WHERE owner_discord_id = ?
		ORDER BY created_at DESC
		LIMIT ?
	`, ownerDiscordID, limit)
	if err != nil {
		return nil, fmt.Errorf("list owned submissions: %w", err)
	}
	defer rows.Close()

	out := make([]OwnedSubmission, 0)
	for rows.Next() {
		var id, model, createdAt string
		var gazeInt, points int
		var blob []byte
		if err := rows.Scan(&id, &model, &gazeInt, &points, &blob, &createdAt); err != nil {
			return nil, fmt.Errorf("scan owned submission: %w", err)
		}
		hDeg, vDeg := 0, 0
		if len(blob) == pointCount*2 {
			up := maxInt(int(blob[0]), int(blob[pointCount+0]))
			left := maxInt(int(blob[1]), int(blob[pointCount+1]))
			down := maxInt(int(blob[2]), int(blob[pointCount+2]))
			right := maxInt(int(blob[3]), int(blob[pointCount+3]))
			hDeg = left + right
			vDeg = up + down
		}
		out = append(out, OwnedSubmission{
			ID:            id,
			URL:           "/?id=" + id,
			Model:         model,
			Gaze:          decodeGaze(gazeInt),
			Points:        points,
			HorizontalDeg: hDeg,
			VerticalDeg:   vDeg,
			CreatedAt:     createdAt,
		})
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("iterate owned submissions: %w", err)
	}
	return out, nil
}

// DeleteOwnedSubmission atomically deletes a submission only if it belongs to `ownerDiscordID`.
func (s *Store) DeleteOwnedSubmission(ctx context.Context, id, ownerDiscordID string) error {
	if ownerDiscordID == "" {
		return ErrNotFound
	}
	res, err := s.db.ExecContext(ctx, `
		DELETE FROM submissions
		WHERE id = ? AND owner_discord_id = ?
	`, id, ownerDiscordID)
	if err != nil {
		return fmt.Errorf("delete submission: %w", err)
	}
	affected, err := res.RowsAffected()
	if err != nil {
		return err
	}
	if affected == 0 {
		return ErrNotFound
	}
	return nil
}

// CreateSession stores a hashed session token with TTL and prunes expired sessions.
func (s *Store) CreateSession(ctx context.Context, rawToken string, user SessionUser, ttl time.Duration) error {
	now := time.Now().Unix()
	expiresAt := time.Now().Add(ttl).Unix()
	_, _ = s.db.ExecContext(ctx, `DELETE FROM sessions WHERE expires_at < ?`, now)
	_, err := s.db.ExecContext(ctx, `
		INSERT INTO sessions (token_hash, discord_id, username, expires_at)
		VALUES (?, ?, ?, ?)
	`, hashSecret(rawToken), user.DiscordID, user.Username, expiresAt)
	return err
}

func (s *Store) GetSession(ctx context.Context, rawToken string) (SessionUser, error) {
	var user SessionUser
	var expiresAt int64
	err := s.db.QueryRowContext(ctx, `
		SELECT discord_id, username, expires_at
		FROM sessions
		WHERE token_hash = ?
	`, hashSecret(rawToken)).Scan(&user.DiscordID, &user.Username, &expiresAt)
	if err != nil {
		if errors.Is(err, sql.ErrNoRows) {
			return user, ErrNotFound
		}
		return user, err
	}
	if time.Now().Unix() > expiresAt {
		_ = s.DeleteSession(ctx, rawToken)
		return SessionUser{}, ErrNotFound
	}
	return user, nil
}

func (s *Store) DeleteSession(ctx context.Context, rawToken string) error {
	_, err := s.db.ExecContext(ctx, `DELETE FROM sessions WHERE token_hash = ?`, hashSecret(rawToken))
	return err
}

// UpsertAPIToken stores (or rotates) a user's hashed vr-fov.exe upload token.
func (s *Store) UpsertAPIToken(ctx context.Context, discordID, rawToken string) error {
	_, err := s.db.ExecContext(ctx, `
		INSERT INTO api_tokens (discord_id, token_hash)
		VALUES (?, ?)
		ON CONFLICT(discord_id) DO UPDATE SET
			token_hash = excluded.token_hash,
			created_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
	`, discordID, hashSecret(rawToken))
	return err
}

func (s *Store) DeleteAPIToken(ctx context.Context, discordID string) error {
	_, err := s.db.ExecContext(ctx, `DELETE FROM api_tokens WHERE discord_id = ?`, discordID)
	return err
}

func (s *Store) HasAPIToken(ctx context.Context, discordID string) (bool, error) {
	var dummy int
	err := s.db.QueryRowContext(ctx, `SELECT 1 FROM api_tokens WHERE discord_id = ?`, discordID).Scan(&dummy)
	if errors.Is(err, sql.ErrNoRows) {
		return false, nil
	}
	return err == nil, err
}

func (s *Store) ResolveAPIToken(ctx context.Context, rawToken string) (string, error) {
	var discordID string
	err := s.db.QueryRowContext(ctx, `
		SELECT discord_id FROM api_tokens WHERE token_hash = ?
	`, hashSecret(rawToken)).Scan(&discordID)
	if err != nil {
		if errors.Is(err, sql.ErrNoRows) {
			return "", ErrNotFound
		}
		return "", err
	}
	return discordID, nil
}
