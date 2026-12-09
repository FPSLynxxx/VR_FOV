package main

import (
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"strconv"
	"strings"
)

const (
	pointCount        = 16
	minAngle          = 0
	maxAngle          = 180
	maxModelLen       = 128
	maxFamilyLen      = 64
	maxIdempotencyLen = 128
)

// Payload matches app/src/fov.rs (WIMFOV format + eye, gaze, points).
type Payload struct {
	Values string `json:"values"`
	Model  string `json:"model"`
	Family string `json:"family"`
	IPD    int    `json:"ipd"`
	Zoom   int    `json:"zoom"`
	Eye    string `json:"eye"`
	Gaze   string `json:"gaze,omitempty"`
	Points int    `json:"points,omitempty"`
}

// ValidatedSubmission holds normalized, server-verified fields ready for SQLite.
type ValidatedSubmission struct {
	Model         string
	Family        string
	Gaze          string
	Points        int
	IPD           int
	HorizontalDeg int
	VerticalDeg   int
	OverlapDeg    int
	Payloads      []Payload
}

func parseValues(raw string) ([pointCount]int, error) {
	var out [pointCount]int
	parts := strings.Split(raw, ",")
	if len(parts) != pointCount {
		return out, fmt.Errorf("expected %d values, got %d", pointCount, len(parts))
	}
	for i, p := range parts {
		trimmed := strings.TrimSpace(p)
		if trimmed == "" {
			return out, fmt.Errorf("empty FOV value at index %d", i)
		}
		v, err := strconv.Atoi(trimmed)
		if err != nil {
			return out, fmt.Errorf("non-integer FOV value at index %d", i)
		}
		if v < minAngle || v > maxAngle {
			return out, fmt.Errorf("angle %d out of range [%d, %d]", v, minAngle, maxAngle)
		}
		out[i] = v
	}
	return out, nil
}

// ValidatePayloads checks every client payload against WIMFOV and app/src/fov.rs invariants.
func ValidatePayloads(payloads []Payload) (ValidatedSubmission, error) {
	var zero ValidatedSubmission
	if len(payloads) != 3 {
		return zero, fmt.Errorf("expected 3 eye payloads (left, right, both), got %d", len(payloads))
	}

	var leftVals, rightVals, bothVals [pointCount]int
	var hasLeft, hasRight, hasBoth bool
	normalized := make([]Payload, 0, 3)

	for _, p := range payloads {
		p.Model = strings.TrimSpace(p.Model)
		p.Family = strings.TrimSpace(p.Family)
		if len(p.Model) == 0 || len(p.Model) > maxModelLen {
			return zero, fmt.Errorf("model must be 1..%d bytes", maxModelLen)
		}
		if len(p.Family) > maxFamilyLen {
			return zero, fmt.Errorf("family exceeds %d bytes", maxFamilyLen)
		}
		if p.IPD < 0 || p.IPD > 12000 {
			return zero, errors.New("ipd out of valid range 0..12000")
		}
		if p.Zoom <= 0 || p.Zoom > 10000 {
			return zero, errors.New("zoom out of valid range 1..10000")
		}
		if p.Gaze == "" {
			p.Gaze = "fixed"
		}
		if p.Gaze != "fixed" && p.Gaze != "follow" {
			return zero, fmt.Errorf("invalid gaze %q", p.Gaze)
		}
		if p.Points == 0 {
			p.Points = pointCount
		}
		if p.Points != 4 && p.Points != 8 && p.Points != 16 {
			return zero, fmt.Errorf("invalid points %d (must be 4, 8, or 16)", p.Points)
		}

		vals, err := parseValues(p.Values)
		if err != nil {
			return zero, fmt.Errorf("%s eye: %w", p.Eye, err)
		}

		switch p.Eye {
		case "left":
			if hasLeft {
				return zero, errors.New("duplicate left eye payload")
			}
			hasLeft = true
			leftVals = vals
		case "right":
			if hasRight {
				return zero, errors.New("duplicate right eye payload")
			}
			hasRight = true
			rightVals = vals
		case "both":
			if hasBoth {
				return zero, errors.New("duplicate both eyes payload")
			}
			hasBoth = true
			bothVals = vals
		default:
			return zero, fmt.Errorf("invalid eye %q", p.Eye)
		}
		normalized = append(normalized, p)
	}

	if !(hasLeft && hasRight && hasBoth) {
		return zero, errors.New("payloads must contain left, right, and both eyes")
	}

	// Ensure metadata is consistent across all 3 eye payloads.
	ref := normalized[0]
	for _, p := range normalized[1:] {
		if p.Model != ref.Model || p.Family != ref.Family || p.Gaze != ref.Gaze || p.Points != ref.Points || p.IPD != ref.IPD {
			return zero, errors.New("inconsistent metadata across eye payloads")
		}
	}

	// Verify both[i] == max(left[i], right[i]) per app/src/fov.rs::combine.
	for i := 0; i < pointCount; i++ {
		expected := leftVals[i]
		if rightVals[i] > expected {
			expected = rightVals[i]
		}
		if bothVals[i] != expected {
			return zero, fmt.Errorf("both-eyes value mismatch at index %d (got %d, expected %d)", i, bothVals[i], expected)
		}
	}

	// WIMFOV indices: 0=up, 1=left, 2=down, 3=right.
	overlapLeft := minInt(leftVals[1], rightVals[1])
	overlapRight := minInt(leftVals[3], rightVals[3])

	return ValidatedSubmission{
		Model:         ref.Model,
		Family:        ref.Family,
		Gaze:          ref.Gaze,
		Points:        ref.Points,
		IPD:           ref.IPD,
		HorizontalDeg: bothVals[1] + bothVals[3],
		VerticalDeg:   bothVals[0] + bothVals[2],
		OverlapDeg:    overlapLeft + overlapRight,
		Payloads:      normalized,
	}, nil
}

// SanitizeIdempotencyKey accepts ASCII [A-Za-z0-9._:-] up to 128 chars.
func SanitizeIdempotencyKey(raw string) (string, bool) {
	trimmed := strings.TrimSpace(raw)
	if len(trimmed) == 0 || len(trimmed) > maxIdempotencyLen {
		return "", false
	}
	for i := 0; i < len(trimmed); i++ {
		b := trimmed[i]
		ok := (b >= 'a' && b <= 'z') ||
			(b >= 'A' && b <= 'Z') ||
			(b >= '0' && b <= '9') ||
			b == '.' || b == '_' || b == '-' || b == ':'
		if !ok {
			return "", false
		}
	}
	return trimmed, true
}

func newSubmissionID() (string, error) {
	var b [12]byte
	if _, err := rand.Read(b[:]); err != nil {
		return "", err
	}
	return "fov_" + hex.EncodeToString(b[:]), nil
}

func minInt(a, b int) int {
	if a < b {
		return a
	}
	return b
}
