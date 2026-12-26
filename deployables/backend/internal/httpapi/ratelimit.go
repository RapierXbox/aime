package httpapi

import (
	"net"
	"net/http"
	"net/netip"
	"strings"
	"sync"
	"time"

	"golang.org/x/time/rate"
)

// token bucket per client ip
type ipLimiter struct {
	limit  rate.Limit
	burst  int
	refill time.Duration // an idle bucket is full again after this, so forgetting it changes nothing

	mu        sync.Mutex
	seen      map[string]*ipEntry
	overflow  *rate.Limiter // shared by everyone who does not fit into seen
	lastSweep time.Time
}

type ipEntry struct {
	lim  *rate.Limiter
	last time.Time
}

const maxTracked = 10_000

func newIPLimiter(limit rate.Limit, burst int) *ipLimiter {
	return &ipLimiter{
		limit:     limit,
		burst:     burst,
		refill:    time.Duration(float64(burst) / float64(limit) * float64(time.Second)),
		seen:      make(map[string]*ipEntry),
		overflow:  rate.NewLimiter(limit, burst),
		lastSweep: time.Now(),
	}
}

const day = 24 * time.Hour

// newSignupLimiter remembers an address for a day, so it can run full. whoever does not fit in then shares
// what one address may do at the login: enough for real people, and nobody can close the sign up for all
func newSignupLimiter(perDay int) *ipLimiter {
	l := newIPLimiter(rate.Every(day/time.Duration(perDay)), perDay)
	l.overflow = rate.NewLimiter(rate.Every(3*time.Second), 10)
	return l
}

func (l *ipLimiter) size() int {
	l.mu.Lock()
	defer l.mu.Unlock()
	return len(l.seen)
}

func (l *ipLimiter) allow(ip string, now time.Time) bool {
	key := limitKey(ip)
	l.mu.Lock()
	defer l.mu.Unlock()

	if now.Sub(l.lastSweep) > l.refill {
		for k, e := range l.seen {
			if now.Sub(e.last) > l.refill {
				delete(l.seen, k)
			}
		}
		l.lastSweep = now
	}

	e, ok := l.seen[key]
	if !ok {
		if len(l.seen) >= maxTracked {
			return l.overflow.AllowN(now, 1)
		}
		e = &ipEntry{lim: rate.NewLimiter(l.limit, l.burst)}
		l.seen[key] = e
	}
	e.last = now
	return e.lim.AllowN(now, 1)
}

// limitKey: an ipv6 client owns at least a /64 and could otherwise take a new address per request
func limitKey(ip string) string {
	addr, err := netip.ParseAddr(ip)
	if err != nil {
		return ip
	}
	addr = addr.Unmap().WithZone("")
	if addr.Is4() {
		return addr.String()
	}
	prefix, _ := addr.Prefix(64) // cannot fail for ipv6
	return prefix.String()
}

func (s *Server) RateLimit(l *ipLimiter, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !l.allow(s.clientIP(r), time.Now()) {
			s.Metrics.IncRateLimited(routeLabel(r))
			w.Header().Set("Retry-After", "10")
			s.writeError(w, http.StatusTooManyRequests, "too many requests")
			return
		}
		next.ServeHTTP(w, r)
	})
}

// the last X-Forwarded-For hop is the only one a client cannot forge
func (s *Server) clientIP(r *http.Request) string {
	if s.Cfg.TrustProxy {
		if xff := r.Header.Values("X-Forwarded-For"); len(xff) > 0 {
			parts := strings.Split(xff[len(xff)-1], ",")
			if ip := net.ParseIP(strings.TrimSpace(parts[len(parts)-1])); ip != nil {
				return ip.String()
			}
		}
	}
	host, _, err := net.SplitHostPort(r.RemoteAddr)
	if err != nil {
		return r.RemoteAddr
	}
	return host
}
