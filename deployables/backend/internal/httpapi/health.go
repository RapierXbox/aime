package httpapi

import (
	"context"
	"net/http"
	"sync"
	"time"
)

func (s *Server) handleHealth(w http.ResponseWriter, r *http.Request) {
	s.writeJSON(w, http.StatusOK, map[string]string{"status": "healthy"})
}

// readyz is public and unauthenticated; one db ping per second is plenty, more would just drain the pool
type readyCache struct {
	mu  sync.Mutex
	at  time.Time
	err error
}

const readyCacheFor = time.Second

func (s *Server) handleReady(w http.ResponseWriter, r *http.Request) {
	ready := &s.ready
	ready.mu.Lock()
	if time.Since(ready.at) > readyCacheFor {
		// not the request context: a caller that hangs up would be cached as a dead database for everyone,
		// and caddy takes the backend out of service on that
		pingCtx, cancel := context.WithTimeout(context.WithoutCancel(r.Context()), 2*time.Second)
		ready.err = s.Store.Ping(pingCtx)
		cancel()
		ready.at = time.Now()
	}
	err := ready.err
	ready.mu.Unlock()

	if err != nil {
		s.Log.Error("readiness check failed", "error", err)
		s.writeJSON(w, http.StatusServiceUnavailable, map[string]string{"status": "degraded"})
		return
	}
	s.writeJSON(w, http.StatusOK, map[string]string{"status": "ready"})
}
