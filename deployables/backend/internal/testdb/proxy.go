package testdb

import (
	"bytes"
	"net"
	"net/url"
	"sync/atomic"
	"testing"
)

// LoseCommit is a proxy in front of the database. after arm the next commit goes through, but the connection
// is closed instead of saying so
func LoseCommit(t testing.TB, dbURL string) (proxyURL string, arm func()) {
	t.Helper()
	u, err := url.Parse(dbURL)
	if err != nil {
		t.Fatal(err)
	}
	server := u.Host
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = l.Close() })

	var armed atomic.Bool
	commit := []byte("Q\x00\x00\x00\x0bcommit\x00") // the query message of the protocol
	pipe := func(client net.Conn) {
		defer func() { _ = client.Close() }()
		db, err := net.Dial("tcp", server)
		if err != nil {
			return
		}
		defer func() { _ = db.Close() }()
		var lose atomic.Bool
		go func() {
			buf := make([]byte, 32<<10)
			for {
				n, err := client.Read(buf)
				if bytes.Contains(buf[:n], commit) && armed.CompareAndSwap(true, false) {
					lose.Store(true)
				}
				if _, werr := db.Write(buf[:n]); err != nil || werr != nil {
					_ = db.Close()
					return
				}
			}
		}()
		buf := make([]byte, 32<<10)
		for {
			n, err := db.Read(buf)
			if lose.Load() { // this is the answer to the commit, so it is done
				return
			}
			if _, werr := client.Write(buf[:n]); err != nil || werr != nil {
				return
			}
		}
	}
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			go pipe(c)
		}
	}()

	u.Host = l.Addr().String()
	q := u.Query()
	q.Set("sslmode", "disable")
	u.RawQuery = q.Encode()
	return u.String(), func() { armed.Store(true) }
}
