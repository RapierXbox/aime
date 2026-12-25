package httpapi

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"io"
	"net/http"
	"net/url"
	"reflect"
	"strconv"
	"strings"
	"testing"

	"github.com/go-webauthn/webauthn/protocol/webauthncbor"
	"github.com/go-webauthn/webauthn/protocol/webauthncose"

	"github.com/rapierxbox/aime/backend/internal/auth"
	"github.com/rapierxbox/aime/backend/internal/config"
)

const (
	testRPID   = "aime.example.com"
	testOrigin = "https://aime.example.com"

	flagUP = 0x01 // user present
	flagUV = 0x04 // user verified
	flagBE = 0x08 // backup eligible, a synced passkey
	flagBS = 0x10 // backed up
	flagAT = 0x40 // attested credential data follows
)

var b64 = base64.RawURLEncoding

func passkeysOn(c *config.Config) {
	rp, err := auth.NewRelyingParty(testRPID, []string{testOrigin})
	if err != nil {
		panic(err)
	}
	c.Passkeys = rp
}

// --- the app ---

// appFlow is what the app keeps while the browser is open
type appFlow struct {
	verifier, state string
	ticket          string // the browser gets this one
}

func (a *testAPI) begin(path, token string, extra obj) appFlow {
	a.t.Helper()
	f := appFlow{verifier: rand.Text() + rand.Text(), state: rand.Text()}
	sum := sha256.Sum256([]byte(f.verifier))
	body := obj{"code_challenge": b64.EncodeToString(sum[:]), "redirect_port": 40123, "state": f.state}
	for k, v := range extra {
		body[k] = v
	}
	link := a.want(201, "POST", path, token, body)["url"].(string)
	page, ticket, _ := strings.Cut(link, "#")
	if page != testOrigin+"/v1/passkey" || ticket == "" {
		a.t.Fatalf("link is %q", link)
	}
	f.ticket = ticket
	return f
}

func (a *testAPI) beginLogin() appFlow {
	a.t.Helper()
	return a.begin("/v1/auth/passkey/begin", "", nil)
}

func (a *testAPI) beginAdd(d testDevice) appFlow {
	a.t.Helper()
	return a.begin("/v1/passkeys/begin", d.token, obj{"password": testPassword})
}

// code checks the redirect like the app does and takes the code out
func (a *testAPI) code(f appFlow, res obj) string {
	a.t.Helper()
	u, err := url.Parse(res["redirect"].(string))
	if err != nil || u.Scheme != "http" || u.Host != "127.0.0.1:40123" || u.Query().Get("state") != f.state {
		a.t.Fatalf("redirect is %v", res)
	}
	return u.Query().Get("code")
}

func (f appFlow) redeem(code string) obj { return obj{"code": code, "code_verifier": f.verifier} }

func (f appFlow) add(code, name string) obj {
	return obj{"code": code, "code_verifier": f.verifier, "name": name}
}

// --- the browser and its authenticator ---

type softPasskey struct {
	key        *ecdsa.PrivateKey
	id         []byte
	userHandle []byte
	count      uint32 // sent with the next answer
	synced     bool
}

func newSoftPasskey(t *testing.T) *softPasskey {
	t.Helper()
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	return &softPasskey{key: key, id: []byte(rand.Text())}
}

// answer is what the browser signs. a test changes one part of it
type answer struct {
	kind, challenge, origin string
	crossOrigin             bool
	rpID                    string
	flags                   byte
	userHandle              []byte
	key                     *ecdsa.PrivateKey
}

func (p *softPasskey) answer(kind string, options obj, bend func(*answer)) answer {
	an := answer{
		kind: kind, challenge: options["challenge"].(string), origin: testOrigin, rpID: testRPID,
		flags: flagUP | flagUV, userHandle: p.userHandle, key: p.key,
	}
	if p.synced {
		an.flags |= flagBE | flagBS
	}
	if bend != nil {
		bend(&an)
	}
	return an
}

func (an answer) clientData(t *testing.T) []byte {
	t.Helper()
	out, err := json.Marshal(obj{"type": an.kind, "challenge": an.challenge, "origin": an.origin, "crossOrigin": an.crossOrigin})
	if err != nil {
		t.Fatal(err)
	}
	return out
}

func (an answer) authData(count uint32) []byte {
	rp := sha256.Sum256([]byte(an.rpID))
	return binary.BigEndian.AppendUint32(append(rp[:], an.flags), count)
}

func (p *softPasskey) create(t *testing.T, options obj, bend func(*answer)) obj {
	t.Helper()
	p.userHandle = decode(t, options["user"].(map[string]any)["id"])
	an := p.answer("webauthn.create", options, bend)
	an.flags |= flagAT
	point, err := p.key.PublicKey.Bytes() // 4 || x || y
	if err != nil {
		t.Fatal(err)
	}
	public, err := webauthncbor.Marshal(webauthncose.EC2PublicKeyData{
		PublicKeyData: webauthncose.PublicKeyData{KeyType: int64(webauthncose.EllipticKey), Algorithm: int64(webauthncose.AlgES256)},
		Curve:         int64(webauthncose.P256), XCoord: point[1:33], YCoord: point[33:],
	})
	if err != nil {
		t.Fatal(err)
	}
	data := append(an.authData(p.count), make([]byte, 16)...) // aaguid
	data = binary.BigEndian.AppendUint16(data, uint16(len(p.id)))
	data = append(append(data, p.id...), public...)
	object, err := webauthncbor.Marshal(map[string]any{"fmt": "none", "attStmt": map[string]any{}, "authData": data})
	if err != nil {
		t.Fatal(err)
	}
	return p.credential(obj{"clientDataJSON": b64.EncodeToString(an.clientData(t)), "attestationObject": b64.EncodeToString(object), "transports": []string{"internal"}})
}

func (p *softPasskey) get(t *testing.T, options obj, bend func(*answer)) obj {
	t.Helper()
	an := p.answer("webauthn.get", options, bend)
	client, data := an.clientData(t), an.authData(p.count)
	hash := sha256.Sum256(client)
	signed := sha256.Sum256(append(bytes.Clone(data), hash[:]...))
	signature, err := ecdsa.SignASN1(rand.Reader, an.key, signed[:])
	if err != nil {
		t.Fatal(err)
	}
	return p.credential(obj{"clientDataJSON": b64.EncodeToString(client), "authenticatorData": b64.EncodeToString(data), "signature": b64.EncodeToString(signature), "userHandle": b64.EncodeToString(an.userHandle)})
}

func (p *softPasskey) credential(response obj) obj {
	id := b64.EncodeToString(p.id)
	return obj{"id": id, "rawId": id, "type": "public-key", "response": response}
}

func decode(t *testing.T, text any) []byte {
	t.Helper()
	raw, err := b64.DecodeString(text.(string))
	if err != nil {
		t.Fatal(err)
	}
	return raw
}

func (a *testAPI) options(f appFlow) obj {
	a.t.Helper()
	return a.want(200, "POST", "/v1/passkey/options", "", obj{"ticket": f.ticket})["options"].(map[string]any)
}

func (a *testAPI) finish(f appFlow, credential obj) (int, obj) {
	a.t.Helper()
	return a.do("POST", "/v1/passkey/finish", "", obj{"ticket": f.ticket, "credential": credential})
}

// approve is the browser part of a flow without surprises, it returns the code
func (a *testAPI) approve(f appFlow, p *softPasskey) string {
	a.t.Helper()
	options := a.options(f)
	credential := obj(nil)
	if options["user"] != nil {
		credential = p.create(a.t, options, nil)
	} else {
		credential = p.get(a.t, options, nil)
	}
	return a.code(f, a.want(200, "POST", "/v1/passkey/finish", "", obj{"ticket": f.ticket, "credential": credential}))
}

func (a *testAPI) addPasskey(d testDevice, p *softPasskey) int64 {
	a.t.Helper()
	f := a.beginAdd(d)
	res := a.want(201, "POST", "/v1/passkeys", d.token, f.add(a.approve(f, p), "phone"))
	return int64(res["id"].(float64))
}

// passkeyLogin is the whole way up to the enrollment token
func (a *testAPI) passkeyLogin(p *softPasskey) string {
	a.t.Helper()
	f := a.beginLogin()
	return a.want(200, "POST", "/v1/auth/passkey/redeem", "", f.redeem(a.approve(f, p)))["enrollment_token"].(string)
}

func (a *testAPI) enroll(token string) (int, obj) {
	a.t.Helper()
	pub, _ := newDeviceKey(a.t)
	return a.do("POST", "/v1/devices", "", obj{"enrollment_token": token, "name": "desktop", "public_key": pub})
}

func itoa(id int64) string { return strconv.FormatInt(id, 10) }

// --- tests ---

func TestPasskeyLogin(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	a.signUp() // someone else
	d := a.signUp()
	p := newSoftPasskey(t)
	id := a.addPasskey(d, p)

	status, res := a.enroll(a.passkeyLogin(p))
	if status != 201 {
		t.Fatalf("enroll: %d %v", status, res)
	}
	devices := a.want(200, "GET", "/v1/devices", d.token, nil)["devices"].([]any)
	if len(devices) != 2 || devices[1].(map[string]any)["id"] != res["device_id"] {
		t.Errorf("the new device is not on the account of the passkey: %v", devices)
	}

	path := "/v1/passkeys/" + itoa(id)
	a.want(204, "PATCH", path, d.token, obj{"name": " security key "})
	passkeys := a.want(200, "GET", "/v1/passkeys", d.token, nil)["passkeys"].([]any)
	got := passkeys[0].(map[string]any)
	if len(passkeys) != 1 || got["name"] != "security key" || got["last_used"] == nil {
		t.Errorf("got %v", passkeys)
	}
	if logs := a.logs.String(); strings.Contains(logs, d.email) || strings.Contains(logs, b64.EncodeToString(p.id)) {
		t.Error("the log names the account or the passkey")
	}
}

func TestPasskeyOptionsAreStrict(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	d := a.signUp()
	p := newSoftPasskey(t)
	a.addPasskey(d, p)

	login := a.options(a.beginLogin())
	if login["rpId"] != testRPID || login["userVerification"] != "required" || login["allowCredentials"] != nil {
		t.Errorf("login options: %v", login)
	}
	f := a.beginAdd(d)
	res := a.want(200, "POST", "/v1/passkey/options", "", obj{"ticket": f.ticket})
	add := res["options"].(map[string]any)
	selection := add["authenticatorSelection"].(map[string]any)
	if res["email"] != d.email || selection["residentKey"] != "required" || selection["userVerification"] != "required" {
		t.Errorf("registration options: %v", res)
	}
	exclude, _ := add["excludeCredentials"].([]any)
	if len(exclude) != 1 || exclude[0].(map[string]any)["id"] != b64.EncodeToString(p.id) {
		t.Errorf("a second passkey on the same authenticator is not excluded: %v", exclude)
	}
	if handle := decode(t, add["user"].(map[string]any)["id"]); len(handle) != 16 || !bytes.Equal(handle, p.userHandle) {
		t.Errorf("user handle %x, the first passkey has %x", handle, p.userHandle)
	}
}

func TestWrongPasskeyAnswers(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	d, other := a.signUp(), a.signUp()
	p, theirs, unknown := newSoftPasskey(t), newSoftPasskey(t), newSoftPasskey(t)
	a.addPasskey(d, p)
	a.addPasskey(other, theirs)
	unknown.userHandle = p.userHandle

	both := map[string]func(*answer){
		"phishing site":      func(an *answer) { an.origin = "https://aime-example.com" },
		"http":               func(an *answer) { an.origin = "http://aime.example.com" },
		"other port":         func(an *answer) { an.origin = testOrigin + ":8443" },
		"in a frame":         func(an *answer) { an.crossOrigin = true },
		"other rp id":        func(an *answer) { an.rpID = "example.com" },
		"user not verified":  func(an *answer) { an.flags &^= flagUV },
		"nobody was present": func(an *answer) { an.flags &^= flagUP },
		"other challenge":    func(an *answer) { an.challenge = b64.EncodeToString(make([]byte, 32)) },
		"other ceremony":     func(an *answer) { an.kind = "payment.get" },
	}
	login := map[string]func(*answer){
		"signed with another key": func(an *answer) { an.key = theirs.key },
		"another account":         func(an *answer) { an.userHandle = theirs.userHandle },
		"no account":              func(an *answer) { an.userHandle = nil },
		"synced all of a sudden":  func(an *answer) { an.flags |= flagBE },
	}
	for name, bend := range both {
		login[name] = bend
	}

	refused := obj{"error": passkeyRefused}
	for name, bend := range login {
		f := a.beginLogin()
		options := a.options(f)
		if status, res := a.finish(f, p.get(t, options, bend)); status != 401 || !reflect.DeepEqual(res, refused) {
			t.Errorf("login, %s: got %d %v", name, status, res)
		}
		// the challenge is gone, also for the right answer
		if status, _ := a.finish(f, p.get(t, options, nil)); status != 404 {
			t.Errorf("login, %s: another try with the same challenge got %d", name, status)
		}
	}
	for name, bend := range both {
		f := a.beginAdd(d)
		if status, res := a.finish(f, newSoftPasskey(t).create(t, a.options(f), bend)); status != 401 || !reflect.DeepEqual(res, refused) {
			t.Errorf("registration, %s: got %d %v", name, status, res)
		}
	}

	// nothing tells an unknown passkey from a wrong signature
	f := a.beginLogin()
	if status, res := a.finish(f, unknown.get(t, a.options(f), nil)); status != 401 || !reflect.DeepEqual(res, refused) {
		t.Errorf("unknown passkey: got %d %v", status, res)
	}
	f = a.beginLogin()
	a.options(f)
	if status, _ := a.finish(f, obj{"id": "x"}); status != 401 {
		t.Errorf("no passkey answer at all: got %d", status)
	}
}

func TestPasskeyChallengeWorksOnce(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	d := a.signUp()
	p := newSoftPasskey(t)
	a.addPasskey(d, p)

	first := a.beginLogin()
	options := a.options(first)
	signed := p.get(t, options, nil)

	// an answer someone recorded does not fit another login
	second := a.beginLogin()
	a.options(second)
	if status, _ := a.finish(second, signed); status != 401 {
		t.Errorf("replayed in another login: %d", status)
	}

	got := parallel(8, func() int {
		status, _ := a.finish(first, signed)
		return status
	})
	if want := map[int]int{200: 1, 404: 7}; !reflect.DeepEqual(got, want) {
		t.Errorf("one challenge answered 8 times: %v, want %v", got, want)
	}

	// a reload of the page voids the challenge before
	third := a.beginLogin()
	old := a.options(third)
	a.options(third)
	if status, _ := a.finish(third, p.get(t, old, nil)); status != 401 {
		t.Errorf("answered a challenge that was replaced: %d", status)
	}

	// without a challenge there is nothing to answer
	if status, _ := a.finish(a.beginLogin(), signed); status != 404 {
		t.Errorf("answered before asking for a challenge: %d", status)
	}
}

func TestPasskeyCodeWorksOnce(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	d := a.signUp()
	p := newSoftPasskey(t)

	f := a.beginAdd(d)
	body := f.add(a.approve(f, p), "phone")
	got := parallel(8, func() int {
		status, _ := a.do("POST", "/v1/passkeys", d.token, body)
		return status
	})
	if want := map[int]int{201: 1, 400: 7}; !reflect.DeepEqual(got, want) {
		t.Errorf("one registration redeemed 8 times: %v, want %v", got, want)
	}

	f = a.beginLogin()
	body = f.redeem(a.approve(f, p))
	got = parallel(8, func() int {
		status, _ := a.do("POST", "/v1/auth/passkey/redeem", "", body)
		return status
	})
	if want := map[int]int{200: 1, 401: 7}; !reflect.DeepEqual(got, want) {
		t.Errorf("one login redeemed 8 times: %v, want %v", got, want)
	}
}

func TestExpiredPasskeyFlow(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	d := a.signUp()
	p := newSoftPasskey(t)
	a.addPasskey(d, p)
	expire := func() { a.exec("UPDATE passkey_flows SET expires_at = now() - interval '1 second'") }

	f := a.beginLogin()
	options := a.options(f)
	expire()
	a.want(404, "POST", "/v1/passkey/options", "", obj{"ticket": f.ticket})
	if status, _ := a.finish(f, p.get(t, options, nil)); status != 404 {
		t.Errorf("answered an expired challenge: %d", status)
	}

	f = a.beginLogin()
	code := a.approve(f, p)
	expire()
	a.want(401, "POST", "/v1/auth/passkey/redeem", "", f.redeem(code))

	f = a.beginAdd(d)
	code = a.approve(f, newSoftPasskey(t))
	expire()
	a.want(400, "POST", "/v1/passkeys", d.token, f.add(code, "phone"))

	if purged, err := a.Store.PurgeExpired(t.Context()); err != nil || purged.PasskeyFlows != 3 {
		t.Errorf("purged %+v, %v", purged, err)
	}
}

// a program that reads the code out of the redirect does not have the verifier
func TestPasskeyCodeNeedsTheAppThatStarted(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	d := a.signUp()
	p := newSoftPasskey(t)
	a.addPasskey(d, p)

	f := a.beginLogin()
	code := a.approve(f, p)
	thief := a.beginLogin()
	for name, body := range map[string]obj{
		"verifier of another login": thief.redeem(code),
		"no verifier":               {"code": code},
		"ticket as verifier":        {"code": code, "code_verifier": f.ticket},
		"ticket as code":            f.redeem(f.ticket),
	} {
		if status, _ := a.do("POST", "/v1/auth/passkey/redeem", "", body); status != 401 {
			t.Errorf("%s: got %d", name, status)
		}
	}
	a.want(200, "POST", "/v1/auth/passkey/redeem", "", f.redeem(code)) // and the thief did not break it
}

// a code of someone else must not end up in an account or app it was not made for
func TestPasskeyAccountsAreNotMixedUp(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	d, attacker := a.signUp(), a.signUp()
	theirs := newSoftPasskey(t)
	a.addPasskey(attacker, theirs)

	// login csrf: the app of the victim gets the code of a login the attacker did
	bait := a.beginLogin()
	code := a.approve(bait, theirs)
	victim := a.beginLogin()
	a.want(401, "POST", "/v1/auth/passkey/redeem", "", victim.redeem(code))

	// the victim is talked into adding their passkey to the account of the attacker. the browser of the
	// victim sends the code to the victims machine, with the session there it does nothing
	bait = a.beginAdd(attacker)
	code = a.approve(bait, newSoftPasskey(t))
	a.want(400, "POST", "/v1/passkeys", d.token, bait.add(code, "phone"))
	for _, account := range []testDevice{d, attacker} {
		want := 0
		if account.id == attacker.id {
			want = 1
		}
		if got := a.want(200, "GET", "/v1/passkeys", account.token, nil)["passkeys"].([]any); len(got) != want {
			t.Errorf("account %d has %d passkeys, want %d", account.account, len(got), want)
		}
	}

	// one kind of code is not good for the other
	a.want(401, "POST", "/v1/auth/passkey/redeem", "", bait.redeem(code))
	login := a.beginLogin()
	a.want(400, "POST", "/v1/passkeys", attacker.token, login.add(a.approve(login, theirs), "phone"))

	// ids of other accounts are not found
	id := itoa(a.addPasskey(attacker, newSoftPasskey(t)))
	a.want(404, "PATCH", "/v1/passkeys/"+id, d.token, obj{"name": "mine now"})
	a.want(404, "DELETE", "/v1/passkeys/"+id, d.token, obj{"password": testPassword})
}

func TestPasskeyCounter(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	d := a.signUp()
	login := func(p *softPasskey, count uint32) int {
		t.Helper()
		p.count = count
		f := a.beginLogin()
		status, _ := a.finish(f, p.get(t, a.options(f), nil))
		return status
	}

	key := newSoftPasskey(t)
	key.count = 5
	a.addPasskey(d, key)
	for _, step := range []struct {
		count uint32
		want  int
	}{{6, 200}, {6, 401}, {3, 401}, {0, 401}, {7, 200}} { // a refused count does not lock the real key out
		if got := login(key, step.count); got != step.want {
			t.Errorf("security key with count %d: got %d, want %d", step.count, got, step.want)
		}
	}
	key.count = 8
	got := parallel(6, func() int {
		f := a.beginLogin()
		status, _ := a.finish(f, key.get(t, a.options(f), nil))
		return status
	})
	if want := map[int]int{200: 1, 401: 5}; !reflect.DeepEqual(got, want) {
		t.Errorf("6 logins with the same count: %v, want %v", got, want)
	}

	synced := newSoftPasskey(t)
	synced.synced = true
	a.addPasskey(d, synced)
	for _, count := range []uint32{0, 0, 9, 2, 0} { // each device it is synced to may count for itself
		if got := login(synced, count); got != 200 {
			t.Errorf("synced passkey with count %d: got %d", count, got)
		}
	}
	platform := newSoftPasskey(t) // bound to its device and without a counter, like windows hello
	a.addPasskey(d, platform)
	for range 2 {
		if got := login(platform, 0); got != 200 {
			t.Errorf("passkey without a counter: got %d", got)
		}
	}
}

func TestPasskeysNeedThePassword(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	d := a.signUp()
	p := newSoftPasskey(t)
	id := itoa(a.addPasskey(d, p))
	begin := obj{"code_challenge": b64.EncodeToString(make([]byte, 32)), "redirect_port": 40123, "state": rand.Text(), "password": "wrong password!"}
	a.want(401, "POST", "/v1/passkeys/begin", d.token, begin)
	a.want(401, "DELETE", "/v1/passkeys/"+id, d.token, obj{"password": "wrong password!"})
	delete(begin, "password")
	a.want(401, "POST", "/v1/passkeys/begin", d.token, begin)

	// deleting ends what was started with it, the password still works
	f := a.beginLogin()
	code := a.approve(f, p)
	token := a.passkeyLogin(p)
	a.want(204, "DELETE", "/v1/passkeys/"+id, d.token, obj{"password": testPassword})
	a.want(401, "POST", "/v1/auth/passkey/redeem", "", f.redeem(code))
	if status, _ := a.enroll(token); status != 401 {
		t.Errorf("a token of the deleted passkey enrolled a device: %d", status)
	}
	f = a.beginLogin()
	if status, _ := a.finish(f, p.get(t, a.options(f), nil)); status != 401 {
		t.Errorf("the deleted passkey still logs in: %d", status)
	}
	a.enrollmentToken(d.email, testPassword)

	// a registration someone started with the old password ends with it
	f = a.beginAdd(d)
	code = a.approve(f, newSoftPasskey(t))
	a.want(204, "POST", "/v1/account/password", d.token, obj{"current_password": testPassword, "new_password": "another long password"})
	a.want(400, "POST", "/v1/passkeys", d.token, f.add(code, "phone"))
}

func TestPasskeyLimitAndUniqueness(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	d, other := a.signUp(), a.signUp()
	p := newSoftPasskey(t)
	a.addPasskey(d, p)

	f := a.beginAdd(other)
	copied := newSoftPasskey(t)
	copied.id = p.id
	a.want(409, "POST", "/v1/passkeys", other.token, f.add(a.approve(f, copied), "copy"))

	// p is the only one so far, now one place is left
	a.exec("INSERT INTO passkeys (account_id, name, credential_id, public_key, transports, sign_count, backup_eligible) " +
		"SELECT account_id, name, uuid_send(gen_random_uuid()), public_key, transports, 0, true " +
		"FROM passkeys, generate_series(1, " + strconv.Itoa(maxPasskeys-2) + ")")
	var waiting [4]obj
	for i := range waiting {
		f := a.beginAdd(d)
		waiting[i] = f.add(a.approve(f, newSoftPasskey(t)), "phone")
	}
	a.exec("UPDATE passkey_flows SET expires_at = now() + interval '1 hour'") // password hashing is slow with -race
	next := make(chan obj, len(waiting))
	for _, body := range waiting {
		next <- body
	}
	got := parallel(len(waiting), func() int {
		status, _ := a.do("POST", "/v1/passkeys", d.token, <-next)
		return status
	})
	if want := map[int]int{201: 1, 409: 3}; !reflect.DeepEqual(got, want) {
		t.Errorf("4 at once for the last place: %v, want %v", got, want)
	}
	begin := obj{"code_challenge": b64.EncodeToString(make([]byte, 32)), "redirect_port": 40123, "state": rand.Text(), "password": testPassword}
	a.want(409, "POST", "/v1/passkeys/begin", d.token, begin)
}

func TestPasskeyBeginInput(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	good := func() obj {
		return obj{"code_challenge": b64.EncodeToString(make([]byte, 32)), "redirect_port": 40123, "state": rand.Text()}
	}
	a.want(201, "POST", "/v1/auth/passkey/begin", "", good())
	for key, values := range map[string][]any{
		"code_challenge": {"", "plain", b64.EncodeToString(make([]byte, 31))},
		"redirect_port":  {0, 80, 65536, -1},
		"state":          {"", "short", "0123456789abcdef&code=evil", "0123456789abcdef\r\nx: y", strings.Repeat("a", 129)},
	} {
		for _, value := range values {
			body := good()
			body[key] = value
			if status, _ := a.do("POST", "/v1/auth/passkey/begin", "", body); status != 400 {
				t.Errorf("%s = %q: got %d, want 400", key, value, status)
			}
		}
	}
}

func TestPasskeysAreOffByDefault(t *testing.T) {
	a := newTestAPI(t, nil)
	d := a.signUp()
	for _, route := range []string{
		"GET /v1/passkey", "GET /v1/passkey/page.js", "GET /v1/passkeys", "POST /v1/auth/passkey/begin",
		"POST /v1/passkey/options", "POST /v1/passkeys/begin", "DELETE /v1/passkeys/1",
	} {
		method, path, _ := strings.Cut(route, " ")
		if res := a.want(404, method, path, d.token, obj{}); res["error"] != "passkeys are off" {
			t.Errorf("%s: %v", route, res)
		}
	}
}

func TestPasskeyPageIsSelfContained(t *testing.T) {
	a := newTestAPI(t, passkeysOn)
	for path, kind := range map[string]string{
		"/v1/passkey": "text/html", "/v1/passkey/page.js": "text/javascript", "/v1/passkey/page.css": "text/css",
	} {
		res, err := http.Get(a.url + path)
		if err != nil {
			t.Fatal(err)
		}
		body, _ := io.ReadAll(res.Body)
		_ = res.Body.Close()
		csp := res.Header.Get("Content-Security-Policy")
		if res.StatusCode != 200 || !strings.HasPrefix(res.Header.Get("Content-Type"), kind) ||
			!strings.HasPrefix(csp, "default-src 'none'") || strings.Contains(csp, "unsafe") || !strings.Contains(csp, "frame-ancestors 'none'") {
			t.Errorf("%s: %d %v", path, res.StatusCode, res.Header)
		}
		for _, bad := range []string{"https://", "//cdn", "style=", "onclick", "innerHTML", "<script>"} {
			if bytes.Contains(body, []byte(bad)) {
				t.Errorf("%s contains %s", path, bad)
			}
		}
	}
	a.want(404, "GET", "/v1/passkey/passkeys.go", "", nil)
	a.want(404, "GET", "/v1/passkey/..%2fpasskeys.go", "", nil)
}
