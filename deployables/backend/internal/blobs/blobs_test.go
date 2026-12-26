package blobs

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func open(t *testing.T) *Dir {
	t.Helper()
	d, err := Open(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	return d
}

func put(t *testing.T, d *Dir, rel string, age time.Duration) {
	t.Helper()
	p := filepath.Join(d.root, filepath.FromSlash(rel))
	if err := os.MkdirAll(filepath.Dir(p), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(p, []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
	old := time.Now().Add(-age)
	if err := os.Chtimes(p, old, old); err != nil {
		t.Fatal(err)
	}
}

func exists(d *Dir, rel string) bool {
	_, err := os.Stat(filepath.Join(d.root, filepath.FromSlash(rel)))
	return err == nil
}

func TestWriteAndRead(t *testing.T) {
	d := open(t)
	rel, size, sum, err := d.Write(7, strings.NewReader("ciphertext"))
	if err != nil {
		t.Fatal(err)
	}
	want := sha256.Sum256([]byte("ciphertext"))
	if size != 10 || sum != hex.EncodeToString(want[:]) || !strings.HasPrefix(rel, "7/") {
		t.Errorf("got %s %d %s", rel, size, sum)
	}
	f, err := d.Open(rel)
	if err != nil {
		t.Fatal(err)
	}
	raw, err := io.ReadAll(f)
	if cerr := f.Close(); err != nil || cerr != nil || string(raw) != "ciphertext" {
		t.Errorf("read %q, %v, %v", raw, err, cerr)
	}
	if !blobName.MatchString(rel) || !blobName.MatchString(rel+".part") {
		t.Errorf("the sweep would never remove %s", rel)
	}
}

func TestBrokenUploadLeavesNothing(t *testing.T) {
	d := open(t)
	gone := errors.New("client gone")
	_, _, _, err := d.Write(7, io.MultiReader(strings.NewReader("half"), iotestErr{gone}))
	if !errors.Is(err, gone) {
		t.Errorf("got %v", err)
	}
	if left, _ := filepath.Glob(filepath.Join(d.root, "*", "*")); len(left) != 0 {
		t.Errorf("left behind: %v", left)
	}
}

type iotestErr struct{ err error }

func (e iotestErr) Read([]byte) (int, error) { return 0, e.err }

func TestPathsStayInside(t *testing.T) {
	d := open(t)
	outside := filepath.Join(filepath.Dir(d.root), "outside")
	if err := os.WriteFile(outside, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	for _, rel := range []string{"", "..", "../outside", "7/../../outside", outside, "/etc/passwd"} {
		if f, err := d.Open(rel); err == nil {
			_ = f.Close()
			t.Errorf("Open(%q) worked", rel)
		}
		if err := d.Remove(rel); err == nil && rel != "/etc/passwd" { // not absolute on windows, lands inside
			t.Errorf("Remove(%q) worked", rel)
		}
	}
	if _, err := os.Stat(outside); err != nil {
		t.Error("the file outside is gone")
	}
}

func TestSweep(t *testing.T) {
	d := open(t)
	name := strings.Repeat("ab", 16) + ".bin"
	known, orphan, torn, fresh := "1/"+name, "2/"+name, "3/"+name+".part", "4/"+name
	foreign := []string{"notes.txt", "1/notes.txt", "photos/" + name, "1/sub/" + name}
	put(t, d, known, 2*time.Hour)
	put(t, d, orphan, 2*time.Hour)
	put(t, d, torn, 2*time.Hour)
	put(t, d, fresh, time.Minute)
	for _, rel := range foreign {
		put(t, d, rel, 2*time.Hour)
	}

	res, err := d.Sweep(func(rel string) bool { return rel == known }, time.Now().Add(-time.Hour))
	if err != nil {
		t.Fatal(err)
	}
	if res.Files != 2 || res.Bytes != 2 {
		t.Errorf("removed %+v, want 2 files", res)
	}
	for rel, want := range map[string]bool{known: true, orphan: false, torn: false, fresh: true, "2": false} {
		if exists(d, rel) != want {
			t.Errorf("%s: exists is %v", rel, !want)
		}
	}
	for _, rel := range foreign {
		if !exists(d, rel) {
			t.Errorf("%s is not ours and was deleted", rel)
		}
	}
}

func TestSweepAndUploadsDoNotCollide(t *testing.T) {
	d := open(t)
	stop := make(chan struct{})
	done := make(chan struct{})
	go func() {
		defer close(done)
		for {
			select {
			case <-stop:
				return
			default:
				_, _ = d.Sweep(func(string) bool { return true }, time.Now())
			}
		}
	}()
	for range 100 {
		rel, _, _, err := d.Write(7, strings.NewReader("x"))
		if err != nil {
			t.Error(err)
			break
		}
		if err := d.Remove(rel); err != nil {
			t.Error(err)
			break
		}
	}
	close(stop)
	<-done
}
