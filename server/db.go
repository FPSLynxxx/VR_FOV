package main

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	_ "modernc.org/sqlite"
)

var ErrNotFound = errors.New("submission not found")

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

// Compact schema: angles are stored as a fixed 32-byte BLOB (16 uint8 left + 16 uint8 right)
// instead of ~950 bytes of repeated JSON. `both` is derived on read via max(left[i], right[i]).
// No secondary listing indexes are needed because access is strictly by link (PRIMARY KEY id).
const schemaSQL = `
CREATE TABLE IF NOT EXISTS submissions (
	id              TEXT PRIMARY KEY,
	idempotency_key TEXT NOT NULL UNIQUE,
	model           TEXT NOT NULL CHECK (length(model) BETWEEN 1 AND 128),
	family          TEXT NOT NULL CHECK (length(family) <= 64),
	gaze            INTEGER NOT NULL CHECK (gaze IN (0, 1)),
	points          INTEGER NOT NULL CHECK (points IN (4, 8, 16)),
	ipd             INTEGER NOT NULL CHECK (ipd BETWEEN 0 AND 12000),
	zoom            INTEGER NOT NULL CHECK (zoom BETWEEN 1 AND 10000),
	angles_blob     BLOB NOT NULL CHECK (length(angles_blob) = 32),
	submitter_hash  TEXT NOT NULL,
	created_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
) WITHOUT ROWID;
`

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
	sub ValidatedSubmission,
	submitterHash string,
) (string, bool, error) {
	id, err := newSubmissionID()
	if err != nil {
		return "", false, fmt.Errorf("generate id: %w", err)
	}

	res, err := s.db.ExecContext(ctx, `
		INSERT INTO submissions (
			id, idempotency_key, model, family, gaze, points, ipd, zoom,
			angles_blob, submitter_hash
		) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
		ON CONFLICT(idempotency_key) DO NOTHING
	`,
		id,
		idempotencyKey,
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

// GetSubmissionByID fetches a single submission by its unguessable capability ID
// and reconstructs the standard 3-eye VR FOV JSON record from the 32-byte angles BLOB.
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
