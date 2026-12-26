package httpapi

import (
	"crypto/rand"
	"net/http"
	"reflect"
	"strings"
	"testing"

	"github.com/rapierxbox/aime/backend/internal/config"
)

func TestEnrollLoginLogout(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()

	me := a.want(200, "GET", "/v1/account", d.token, nil)
	if me["email"] != d.email || int64(me["account_id"].(float64)) != d.account {
		t.Errorf("session belongs to %v, want account %d", me, d.account)
	}
	a.want(401, "GET", "/v1/account", "", nil)
	a.want(401, "GET", "/v1/account", d.token+"x", nil)

	stranger := a.signUp()
	proof := a.solve(d)
	proof["signature"] = sign(t, stranger.key, proof["nonce"].([]byte))
	a.want(401, "POST", "/v1/auth/verify", "", proof) // right challenge, wrong key

	a.want(204, "POST", "/v1/auth/logout", d.token, nil)
	a.want(401, "GET", "/v1/account", d.token, nil)
}

func TestTokensWorkOnce(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()

	token := a.enrollmentToken(d.email, testPassword)
	pub, _ := newDeviceKey(t)
	got := parallel(8, func() int {
		status, _ := a.do("POST", "/v1/devices", "", obj{"enrollment_token": token, "name": "laptop", "public_key": pub})
		return status
	})
	if want := map[int]int{201: 1, 401: 7}; !reflect.DeepEqual(got, want) {
		t.Errorf("one enrollment token used 8 times: %v, want %v", got, want)
	}

	proof := a.solve(d)
	got = parallel(8, func() int {
		status, _ := a.do("POST", "/v1/auth/verify", "", proof)
		return status
	})
	if want := map[int]int{200: 1, 400: 7}; !reflect.DeepEqual(got, want) {
		t.Errorf("one challenge solved 8 times: %v, want %v", got, want)
	}
}

func TestExpiredCredentials(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	token := a.enrollmentToken(d.email, testPassword)
	proof := a.solve(d)
	for _, table := range []string{"enrollment_tokens", "auth_challanges", "sessions"} {
		a.exec("UPDATE " + table + " SET expires_at = now() - interval '1 second'")
	}

	pub, _ := newDeviceKey(t)
	a.want(401, "POST", "/v1/devices", "", obj{"enrollment_token": token, "name": "laptop", "public_key": pub})
	a.want(400, "POST", "/v1/auth/verify", "", proof)
	a.want(401, "GET", "/v1/account", d.token, nil)
}

func TestPasswordChangeLocksTheOldPasswordOut(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	other := a.addDevice(d)
	token := a.enrollmentToken(d.email, testPassword) // someone who knows the old password got this far
	const next = "another long password"

	a.want(401, "POST", "/v1/account/password", d.token, obj{"current_password": "wrong password!", "new_password": next})
	a.want(204, "POST", "/v1/account/password", d.token, obj{"current_password": testPassword, "new_password": next})

	a.want(200, "GET", "/v1/account", d.token, nil)
	a.want(401, "GET", "/v1/account", other.token, nil)
	a.want(401, "POST", "/v1/auth/password", "", obj{"email": d.email, "password": testPassword})
	a.enrollmentToken(d.email, next)

	pub, _ := newDeviceKey(t)
	status, _ := a.do("POST", "/v1/devices", "", obj{"enrollment_token": token, "name": "intruder", "public_key": pub})
	if status != 401 {
		t.Errorf("a token from before the password change still enrolls a device: %d", status)
	}
}

func TestBadDeviceNameKeepsTheToken(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	token := a.enrollmentToken(d.email, testPassword)
	pub, _ := newDeviceKey(t)

	a.want(400, "POST", "/v1/devices", "", obj{"enrollment_token": token, "name": "lap\x00top", "public_key": pub})
	a.want(201, "POST", "/v1/devices", "", obj{"enrollment_token": token, "name": "  laptop  ", "public_key": pub})
	devices := a.want(200, "GET", "/v1/devices", d.token, nil)["devices"].([]any)
	if name := devices[1].(map[string]any)["name"]; name != "laptop" {
		t.Errorf("name is stored as %q", name)
	}
	a.want(400, "PATCH", "/v1/devices/1", d.token, obj{"name": "a\x00b"})
}

func TestSignUpInput(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	long := rand.Text() // random, postgres would compress a repeated letter
	for len(long) < 4000 {
		long += rand.Text()
	}
	for name, body := range map[string]obj{
		"no at sign":    {"email": "nobody", "password": testPassword},
		"4000 chars":    {"email": long + "@example.com", "password": testPassword},
		"nul in email":  {"email": "a\x00b@example.com", "password": testPassword},
		"short":         {"email": "a@example.com", "password": "short"},
		"unknown field": {"email": "a@example.com", "password": testPassword, "admin": true},
	} {
		if status, res := a.do("POST", "/v1/accounts", "", body); status != 400 {
			t.Errorf("%s: got %d %v, want 400", name, status, res)
		}
	}
	a.want(409, "POST", "/v1/accounts", "", obj{"email": strings.ToUpper(d.email), "password": testPassword})
}

func TestSignUpLimit(t *testing.T) {
	a := newTestAPI(t, func(c *config.Config) { c.SignupsPerDay = 2 })
	account := func(email, password string) obj { return obj{"email": email, "password": password} }
	a.want(400, "POST", "/v1/accounts", "", account("a@example.com", "short")) // does not count
	a.want(201, "POST", "/v1/accounts", "", account("a@example.com", testPassword))
	a.want(201, "POST", "/v1/accounts", "", account("b@example.com", testPassword))
	a.want(429, "POST", "/v1/accounts", "", account("c@example.com", testPassword))
	a.want(200, "POST", "/v1/auth/password", "", account("a@example.com", testPassword)) // login goes on
}

func TestLoginDoesNotTellWhichPartIsWrong(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	known := a.want(401, "POST", "/v1/auth/password", "", obj{"email": d.email, "password": "wrong password!"})
	unknown := a.want(401, "POST", "/v1/auth/password", "", obj{"email": "nobody@example.com", "password": "wrong password!"})
	if !reflect.DeepEqual(known, unknown) {
		t.Errorf("%v differs from %v", known, unknown)
	}
}

func TestPasswordHashingIsBounded(t *testing.T) {
	a := newTestAPI(t, func(c *config.Config) { c.AuthConcurrency = 1 })
	a.argonSem <- struct{}{} // the only slot is taken
	a.want(http.StatusServiceUnavailable, "POST", "/v1/auth/password", "", obj{"email": "a@example.com", "password": testPassword})
	<-a.argonSem
	a.want(401, "POST", "/v1/auth/password", "", obj{"email": "a@example.com", "password": testPassword})
}

func TestDeleteAccountRemovesEverything(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	a.want(201, "POST", "/v1/backups", d.token, []byte("ciphertext"))
	a.want(401, "DELETE", "/v1/account", d.token, obj{"password": "wrong password!"})
	a.want(204, "DELETE", "/v1/account", d.token, obj{"password": testPassword})

	a.want(401, "GET", "/v1/account", d.token, nil)
	a.want(404, "POST", "/v1/auth/challange", "", obj{"device_id": d.id})
	if files := a.blobFiles(); len(files) != 0 {
		t.Errorf("backup files are left: %v", files)
	}
}
