package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	_ "modernc.org/sqlite"
)

type Store struct {
	db *sql.DB
}

// PublicSubmission is the read-API representation (never exposes submitter_hash or idempotency_key).
type PublicSubmission struct {
	ID            string    `json:"id"`
	Model         string    `json:"model"`
	Family        string    `json:"family"`
	Gaze          string    `json:"gaze"`
	Points        int       `json:"points"`
	IPD           int       `json:"ipd"`
	HorizontalDeg int       `json:"horizontalDeg"`
	VerticalDeg   int       `json:"verticalDeg"`
	OverlapDeg    int       `json:"overlapDeg"`
	Payloads      []Payload `json:"payloads"`
	CreatedAt     string    `json:"createdAt"`
}

const schemaSQL = `
CREATE TABLE IF NOT EXISTS submissions (
	id              TEXT PRIMARY KEY,
	idempotency_key TEXT NOT NULL UNIQUE,
	model           TEXT NOT NULL CHECK (length(model) BETWEEN 1 AND 128),
	family          TEXT NOT NULL CHECK (length(family) <= 64),
	gaze            TEXT NOT NULL CHECK (gaze IN ('fixed', 'follow')),
	points          INTEGER NOT NULL CHECK (points IN (4, 8, 16)),
	ipd             INTEGER NOT NULL CHECK (ipd BETWEEN 0 AND 12000),
	horizontal_deg  INTEGER NOT NULL CHECK (horizontal_deg BETWEEN 0 AND 360),
	vertical_deg    INTEGER NOT NULL CHECK (vertical_deg BETWEEN 0 AND 360),
	overlap_deg     INTEGER NOT NULL CHECK (overlap_deg BETWEEN 0 AND 360),
	payloads_json   TEXT NOT NULL,
	submitter_hash  TEXT NOT NULL,
	created_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_submissions_model_gaze ON submissions (model, gaze);
CREATE INDEX IF NOT EXISTS idx_submissions_created_at ON submissions (created_at DESC);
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
	// Single connection eliminates SQLITE_BUSY write lock contention for SQLite.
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

// InsertSubmission stores a validated submission idempotently.
// Returns (id, created, error); when idempotencyKey already exists, created is false and
// the original submission id is returned.
func (s *Store) InsertSubmission(
	ctx context.Context,
	idempotencyKey string,
	sub ValidatedSubmission,
	submitterHash string,
) (string, bool, error) {
	payloadJSON, err := json.Marshal(sub.Payloads)
	if err != nil {
		return "", false, fmt.Errorf("marshal payloads: %w", err)
	}

	id, err := newSubmissionID()
	if err != nil {
		return "", false, fmt.Errorf("generate id: %w", err)
	}

	res, err := s.db.ExecContext(ctx, `
		INSERT INTO submissions (
			id, idempotency_key, model, family, gaze, points, ipd,
			horizontal_deg, vertical_deg, overlap_deg, payloads_json, submitter_hash
		) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
		ON CONFLICT(idempotency_key) DO NOTHING
	`,
		id,
		idempotencyKey,
		sub.Model,
		sub.Family,
		sub.Gaze,
		sub.Points,
		sub.IPD,
		sub.HorizontalDeg,
		sub.VerticalDeg,
		sub.OverlapDeg,
		string(payloadJSON),
		submitterHash,
	)
	if err != nil {
		return "", false, fmt.Errorf("insert submission: %w", err)
	}

	affected, err := res.RowsAffected()
	if err == nil && affected == 1 {
		return id, true, nil
	}

	// Idempotent replay: look up the existing record's ID.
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

func (s *Store) ListSubmissions(ctx context.Context, model, gaze string, limit int) ([]PublicSubmission, error) {
	if limit <= 0 {
		limit = 50
	}
	if limit > 200 {
		limit = 200
	}

	var where []string
	var args []any
	if model != "" {
		where = append(where, "model = ?")
		args = append(args, model)
	}
	if gaze == "fixed" || gaze == "follow" {
		where = append(where, "gaze = ?")
		args = append(args, gaze)
	}

	query := `
		SELECT id, model, family, gaze, points, ipd,
		       horizontal_deg, vertical_deg, overlap_deg, payloads_json, created_at
		FROM submissions
	`
	if len(where) > 0 {
		query += " WHERE " + strings.Join(where, " AND ")
	}
	query += " ORDER BY created_at DESC, rowid DESC LIMIT ?"
	args = append(args, limit)

	rows, err := s.db.QueryContext(ctx, query, args...)
	if err != nil {
		return nil, fmt.Errorf("list submissions: %w", err)
	}
	defer rows.Close()

	out := make([]PublicSubmission, 0)
	for rows.Next() {
		var item PublicSubmission
		var payloadJSON string
		if err := rows.Scan(
			&item.ID,
			&item.Model,
			&item.Family,
			&item.Gaze,
			&item.Points,
			&item.IPD,
			&item.HorizontalDeg,
			&item.VerticalDeg,
			&item.OverlapDeg,
			&payloadJSON,
			&item.CreatedAt,
		); err != nil {
			return nil, fmt.Errorf("scan submission: %w", err)
		}
		if err := json.Unmarshal([]byte(payloadJSON), &item.Payloads); err != nil {
			return nil, fmt.Errorf("unmarshal stored payloads: %w", err)
		}
		out = append(out, item)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("iterate submissions: %w", err)
	}
	return out, nil
}
