package main

import (
	"crypto/rand"
	"encoding/base64"
	"errors"
	"fmt"
	"math"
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

// ValidatedSubmission holds normalized, compact fields ready for SQLite.
type ValidatedSubmission struct {
	Model         string
	Family        string
	Gaze          string
	Points        int
	IPD           int
	Zoom          int
	HorizontalDeg int
	VerticalDeg   int
	OverlapDeg    int
	AnglesBlob    [pointCount * 2]byte // 16 bytes left + 16 bytes right (each 0..=180)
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

	var blob [pointCount * 2]byte
	for i := 0; i < pointCount; i++ {
		blob[i] = byte(leftVals[i])
		blob[pointCount+i] = byte(rightVals[i])
	}

	return ValidatedSubmission{
		Model:         ref.Model,
		Family:        ref.Family,
		Gaze:          ref.Gaze,
		Points:        ref.Points,
		IPD:           ref.IPD,
		Zoom:          ref.Zoom,
		HorizontalDeg: bothVals[1] + bothVals[3],
		VerticalDeg:   bothVals[0] + bothVals[2],
		OverlapDeg:    overlapLeft + overlapRight,
		AnglesBlob:    blob,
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

// newSubmissionID generates a 128-bit cryptographically random capability token
// ("fov_<22 base64url chars>") suitable for unlisted link-only sharing.
func newSubmissionID() (string, error) {
	var b [16]byte
	if _, err := rand.Read(b[:]); err != nil {
		return "", err
	}
	return "fov_" + base64.RawURLEncoding.EncodeToString(b[:]), nil
}

// ReconstructPayloads expands the compact 32-byte BLOB back into the 3-eye WIMFOV payloads.
func ReconstructPayloads(blob []byte, model, family, gaze string, points, ipd, zoom int) ([]Payload, [pointCount]int, [pointCount]int, [pointCount]int, error) {
	var left, right, both [pointCount]int
	if len(blob) != pointCount*2 {
		return nil, left, right, both, fmt.Errorf("invalid angles blob length: %d", len(blob))
	}
	for i := 0; i < pointCount; i++ {
		left[i] = int(blob[i])
		right[i] = int(blob[pointCount+i])
		both[i] = left[i]
		if right[i] > both[i] {
			both[i] = right[i]
		}
	}
	fmtVals := func(v [pointCount]int) string {
		var sb strings.Builder
		for i, n := range v {
			if i > 0 {
				sb.WriteByte(',')
			}
			sb.WriteString(strconv.Itoa(n))
		}
		return sb.String()
	}
	mk := func(v [pointCount]int, eye string) Payload {
		return Payload{
			Values: fmtVals(v),
			Model:  model,
			Family: family,
			IPD:    ipd,
			Zoom:   zoom,
			Eye:    eye,
			Gaze:   gaze,
			Points: points,
		}
	}
	return []Payload{mk(left, "left"), mk(right, "right"), mk(both, "both")}, left, right, both, nil
}

var wimfovAzimuths = [pointCount]float64{
	0, 270, 180, 90,
	315, 225, 135, 45,
	337.5, 292.5, 247.5, 202.5, 157.5, 112.5, 67.5, 22.5,
}

func computeSphereCoverage(vals [pointCount]int) float64 {
	type pt struct{ az, deg float64 }
	pts := make([]pt, pointCount)
	for i := 0; i < pointCount; i++ {
		pts[i] = pt{wimfovAzimuths[i], float64(vals[i])}
	}
	// Insertion sort 16 elements by azimuth.
	for i := 1; i < len(pts); i++ {
		for j := i; j > 0 && pts[j].az < pts[j-1].az; j-- {
			pts[j], pts[j-1] = pts[j-1], pts[j]
		}
	}
	const substeps = 64
	solid := 0.0
	for i := 0; i < len(pts); i++ {
		a0, t0 := pts[i].az, pts[i].deg
		a1, t1 := pts[(i+1)%len(pts)].az, pts[(i+1)%len(pts)].deg
		diff := math.Mod(a1-a0+360.0, 360.0)
		span := (diff * math.Pi / 180.0) / substeps
		for k := 0; k < substeps; k++ {
			f := (float64(k) + 0.5) / substeps
			rad := (t0 + (t1-t0)*f) * math.Pi / 180.0
			solid += (1.0 - math.Cos(rad)) * span
		}
	}
	return math.Round((solid/(4.0*math.Pi))*1000.0) / 10.0
}

func computeStereoOverlap(left, right [pointCount]int) (int, float64) {
	deg := minInt(left[1], right[1]) + minInt(left[3], right[3])
	total := maxInt(left[1], right[1]) + maxInt(left[3], right[3])
	if total == 0 {
		return 0, 0
	}
	pct := math.Round(float64(deg)*1000.0/float64(total)) / 10.0
	return deg, pct
}

func maxInt(a, b int) int {
	if a > b {
		return a
	}
	return b
}

func minInt(a, b int) int {
	if a < b {
		return a
	}
	return b
}
