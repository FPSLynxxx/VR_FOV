package main

import (
	"sync"
	"time"
)

// RateLimiter enforces a per-key sliding window limit with bounded memory cleanup.
type RateLimiter struct {
	mu      sync.Mutex
	maxReq  int
	window  time.Duration
	entries map[string][]time.Time
	lastGC  time.Time
}

func NewRateLimiter(maxReq int, window time.Duration) *RateLimiter {
	if maxReq <= 0 {
		maxReq = 10
	}
	if window <= 0 {
		window = time.Hour
	}
	return &RateLimiter{
		maxReq:  maxReq,
		window:  window,
		entries: make(map[string][]time.Time),
		lastGC:  time.Now(),
	}
}

// Allow returns (true, 0) if the request is allowed, or (false, retryAfter) if rate-limited.
func (rl *RateLimiter) Allow(key string, now time.Time) (bool, time.Duration) {
	rl.mu.Lock()
	defer rl.mu.Unlock()

	cutoff := now.Add(-rl.window)
	if now.Sub(rl.lastGC) > rl.window || len(rl.entries) > 10000 {
		for k, times := range rl.entries {
			kept := pruneBefore(times, cutoff)
			if len(kept) == 0 {
				delete(rl.entries, k)
			} else {
				rl.entries[k] = kept
			}
		}
		rl.lastGC = now
	}

	kept := pruneBefore(rl.entries[key], cutoff)
	if len(kept) >= rl.maxReq {
		retryAfter := kept[0].Add(rl.window).Sub(now)
		if retryAfter < time.Second {
			retryAfter = time.Second
		}
		rl.entries[key] = kept
		return false, retryAfter
	}

	rl.entries[key] = append(kept, now)
	return true, 0
}

func pruneBefore(times []time.Time, cutoff time.Time) []time.Time {
	idx := 0
	for idx < len(times) && times[idx].Before(cutoff) {
		idx++
	}
	if idx == 0 {
		return times
	}
	return append([]time.Time(nil), times[idx:]...)
}
