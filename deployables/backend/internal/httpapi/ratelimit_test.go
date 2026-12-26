package httpapi

import (
	"fmt"
	"net/http/httptest"
	"testing"
	"time"

	"golang.org/x/time/rate"

	"github.com/rapierxbox/aime/backend/internal/config"
)

func allowed(l *ipLimiter, n int, now time.Time, ip func(i int) string) int {
	ok := 0
	for i := range n {
		if l.allow(ip(i), now) {
			ok++
		}
	}
	return ok
}

func same(ip string) func(int) string { return func(int) string { return ip } }

func TestLimiterBurstAndRefill(t *testing.T) {
	l := newIPLimiter(rate.Every(3*time.Second), 10)
	now := time.Now()
	if n := allowed(l, 50, now, same("192.0.2.1")); n != 10 {
		t.Errorf("burst let %d through, want 10", n)
	}
	if n := allowed(l, 50, now, same("192.0.2.2")); n != 10 {
		t.Errorf("another ip got %d, want its own 10", n)
	}
	if n := allowed(l, 50, now.Add(9*time.Second), same("192.0.2.1")); n != 3 {
		t.Errorf("after 9s %d went through, want 3", n)
	}
}

func TestLimiterCountsIPv6BySubnet(t *testing.T) {
	l := newIPLimiter(rate.Every(3*time.Second), 10)
	n := allowed(l, 1000, time.Now(), func(i int) string { return fmt.Sprintf("2001:db8:1:2::%x", i+1) })
	if n != 10 {
		t.Errorf("one /64 got %d requests through with fresh addresses, want 10", n)
	}
}

func TestLimiterStaysClosedWhenFull(t *testing.T) {
	l := newIPLimiter(rate.Every(3*time.Second), 10)
	now := time.Now()
	ip := func(i int) string { return fmt.Sprintf("10.%d.%d.%d", i>>16, i>>8&255, i&255) }
	allowed(l, maxTracked, now, ip)
	if n := allowed(l, 1000, now, same("192.0.2.1")); n != 10 {
		t.Errorf("a new ip got %d requests through a full table, want 10", n)
	}
	// idle buckets make room again
	if n := allowed(l, 50, now.Add(time.Minute), same("192.0.2.2")); n != 10 {
		t.Errorf("after a minute a new ip got %d, want 10", n)
	}
	if l.size() != 1 {
		t.Errorf("%d buckets are left, want 1", l.size())
	}
}

func TestSignupsPerDay(t *testing.T) {
	l := newSignupLimiter(20)
	now := time.Now()
	if n := allowed(l, 50, now, same("192.0.2.1")); n != 20 {
		t.Errorf("%d accounts at once, want 20", n)
	}
	if n := allowed(l, 50, now.Add(12*time.Hour), same("192.0.2.1")); n != 10 {
		t.Errorf("%d more after half a day, want 10", n)
	}
	if n := allowed(l, 50, now.Add(12*time.Hour), same("192.0.2.2")); n != 20 {
		t.Errorf("another address got %d, want its own 20", n)
	}
}

func TestClientIP(t *testing.T) {
	for _, tc := range []struct {
		name  string
		trust bool
		xff   []string
		want  string
	}{
		{"direct, header is ignored", false, []string{"198.51.100.7"}, "192.0.2.1"},
		{"proxy", true, []string{"198.51.100.7"}, "198.51.100.7"},
		{"forged entry in front", true, []string{"203.0.113.9, 198.51.100.7"}, "198.51.100.7"},
		{"forged header line in front", true, []string{"203.0.113.9", "198.51.100.7"}, "198.51.100.7"},
		{"garbage", true, []string{"nonsense"}, "192.0.2.1"},
		{"no header", true, nil, "192.0.2.1"},
	} {
		r := httptest.NewRequest("GET", "/", nil) // from 192.0.2.1
		for _, v := range tc.xff {
			r.Header.Add("X-Forwarded-For", v)
		}
		s := &Server{Cfg: &config.Config{TrustProxy: tc.trust}}
		if got := s.clientIP(r); got != tc.want {
			t.Errorf("%s: got %s, want %s", tc.name, got, tc.want)
		}
	}
}
