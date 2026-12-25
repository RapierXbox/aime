package httpapi

import (
	"context"
	"crypto/sha256"
	"embed"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"regexp"
	"strconv"
	"time"

	"github.com/go-webauthn/webauthn/protocol"
	"github.com/go-webauthn/webauthn/webauthn"

	"github.com/rapierxbox/aime/backend/internal/auth"
	"github.com/rapierxbox/aime/backend/internal/store"
)

// a passkey is one more way to get an enrollment token. browsers only hand one out on the domain it
// belongs to, which the app is not, so the app opens a page of this server in the browser:
//
//	app      POST /v1/auth/passkey/begin   sha256(verifier), port, state  -> link with a ticket
//	browser  POST /v1/passkey/options      ticket                         -> challenge
//	browser  POST /v1/passkey/finish       ticket + signed challenge      -> http://127.0.0.1:port/?code&state
//	app      POST /v1/auth/passkey/redeem  code + verifier                -> enrollment token
//
// a new passkey takes the same way, but starts and ends with a session (and the password). the code only
// works together with the verifier, which never leaves the app: whoever reads the link or the code gets
// nothing, and someone who is talked into using a link of another person sends the code to their own machine

const (
	passkeyFlowTTL  = auth.PasskeyTimeout
	passkeyCodeTTL  = time.Minute // the app is already waiting for it
	maxPasskeys     = 10          // per account
	maxPasskeyBody  = 32 << 10    // 32KiB, some authenticators send a certificate chain nobody asked for
	passkeyRefused  = "passkey not accepted"
	passkeyLinkUsed = "this link is used or expired"
)

//go:embed passkeypage
var passkeyPage embed.FS

// not guessed from the name: go asks the system for that, and with nosniff a wrong answer breaks the page
var passkeyPageTypes = map[string]string{
	"index.html": "text/html; charset=utf-8",
	"page.css":   "text/css; charset=utf-8",
	"page.js":    "text/javascript; charset=utf-8",
}

// withPasskeys answers 404 on every passkey route while they are off, the app hides them then
func (s *Server) withPasskeys(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if s.Cfg.Passkeys == nil {
			s.writeError(w, http.StatusNotFound, "passkeys are off")
			return
		}
		next.ServeHTTP(w, r)
	})
}

// --- the page ---

// GET /v1/passkey and /v1/passkey/{file}
func (s *Server) handlePasskeyPage(w http.ResponseWriter, r *http.Request) {
	name := r.PathValue("file")
	if name == "" {
		name = "index.html"
	}
	content, err := passkeyPage.ReadFile("passkeypage/" + name)
	if err != nil {
		s.writeError(w, http.StatusNotFound, "not found")
		return
	}
	h := w.Header()
	h.Set("Content-Type", passkeyPageTypes[name])
	h.Set("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; "+
		"base-uri 'none'; form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'")
	h.Set("X-Frame-Options", "DENY")
	h.Set("X-Content-Type-Options", "nosniff")
	h.Set("Referrer-Policy", "no-referrer")
	h.Set("Cross-Origin-Opener-Policy", "same-origin")
	h.Set("Cache-Control", "no-store")
	_, _ = w.Write(content) // gone is gone
}

// --- begin ---

type passkeyBegin struct {
	CodeChallenge string `json:"code_challenge"` // pkce S256: base64url(sha256(verifier))
	RedirectPort  int    `json:"redirect_port"`  // where the app listens on 127.0.0.1
	State         string `json:"state"`          // comes back with the code
}

type passkeyBeginRes struct {
	URL       string    `json:"url"`
	ExpiresAt time.Time `json:"expires_at"`
}

// ends up in an url as it is
var stateFormat = regexp.MustCompile(`^[A-Za-z0-9_-]{16,128}$`)

// newPasskeyFlow checks what the app sent. on a problem it writes the answer and returns false
func (s *Server) newPasskeyFlow(w http.ResponseWriter, req passkeyBegin) (ticket string, f store.NewPasskeyFlow, ok bool) {
	challenge, err := base64.RawURLEncoding.DecodeString(req.CodeChallenge)
	if err != nil || len(challenge) != sha256.Size {
		s.writeError(w, http.StatusBadRequest, "invalid code challenge")
		return "", f, false
	}
	if req.RedirectPort < 1024 || req.RedirectPort > 65535 {
		s.writeError(w, http.StatusBadRequest, "invalid redirect port")
		return "", f, false
	}
	if !stateFormat.MatchString(req.State) {
		s.writeError(w, http.StatusBadRequest, "invalid state")
		return "", f, false
	}
	ticket, hash := auth.NewToken()
	return ticket, store.NewPasskeyFlow{TicketHash: hash, CodeChallenge: challenge, RedirectPort: req.RedirectPort, State: req.State}, true
}

func (s *Server) writePasskeyLink(w http.ResponseWriter, ticket string) {
	// behind the # it does not reach any access log
	link := s.Cfg.Passkeys.Config.RPOrigins[0] + "/v1/passkey#" + ticket
	s.writeJSON(w, http.StatusCreated, passkeyBeginRes{URL: link, ExpiresAt: time.Now().Add(passkeyFlowTTL)})
}

// POST /v1/auth/passkey/begin
func (s *Server) handlePasskeyLoginBegin(w http.ResponseWriter, r *http.Request) {
	var req passkeyBegin
	if err := s.decodeJSON(w, r, &req); err != nil {
		return
	}
	ticket, flow, ok := s.newPasskeyFlow(w, req)
	if !ok {
		return
	}
	if err := s.Store.CreatePasskeyLogin(r.Context(), flow, passkeyFlowTTL); err != nil {
		s.Log.Error("failed to create passkey login", "error", err)
		s.writeError(w, http.StatusInternalServerError, "internal")
		return
	}
	s.writePasskeyLink(w, ticket)
}

type addPasskeyBeginReq struct {
	passkeyBegin
	Password string `json:"password"` // like a new device: a stolen session must not be able to stay for good
}

// POST /v1/passkeys/begin
func (s *Server) handleAddPasskeyBegin(w http.ResponseWriter, r *http.Request) {
	accountID, ok := AccountFromContext(r.Context())
	if !ok {
		s.writeUnauthorized(w)
		return
	}
	var req addPasskeyBeginReq
	if err := s.decodeJSON(w, r, &req); err != nil {
		return
	}
	ticket, flow, ok := s.newPasskeyFlow(w, req.passkeyBegin)
	if !ok {
		return
	}
	acct, ok := s.verifyAccountPassword(w, r, accountID, req.Password)
	if !ok {
		return
	}

	existing, err := s.Store.ListPasskeys(r.Context(), accountID)
	if err != nil {
		s.Log.Error("failed to list passkeys", "error", err)
		s.writeError(w, http.StatusInternalServerError, "internal")
		return
	}
	if len(existing) >= maxPasskeys {
		s.writeTooManyPasskeys(w) // checked again when it is added, this is to say it before the browser opens
		return
	}

	err = s.Store.CreatePasskeyRegistration(r.Context(), accountID, acct.PasswordHash, flow, passkeyFlowTTL)
	if errors.Is(err, store.ErrNotFound) {
		s.writeInvalidPassword(w) // changed while we were hashing
		return
	}
	if err != nil {
		s.Log.Error("failed to create passkey registration", "error", err)
		s.writeError(w, http.StatusInternalServerError, "internal")
		return
	}
	s.writePasskeyLink(w, ticket)
}

func (s *Server) writeTooManyPasskeys(w http.ResponseWriter) {
	s.writeError(w, http.StatusConflict, fmt.Sprintf("an account can have %d passkeys, delete one first", maxPasskeys))
}

// --- the browser part ---

// passkeyUser is one account with the passkeys that matter for the call at hand
type passkeyUser struct {
	store.PasskeyUser
	credentials []webauthn.Credential
}

func (u passkeyUser) WebAuthnID() []byte                         { return u.Handle }
func (u passkeyUser) WebAuthnName() string                       { return u.Email }
func (u passkeyUser) WebAuthnDisplayName() string                { return u.Email }
func (u passkeyUser) WebAuthnCredentials() []webauthn.Credential { return u.credentials }

func toWebAuthn(c store.PasskeyCredential) webauthn.Credential {
	out := webauthn.Credential{
		ID:            c.ID,
		PublicKey:     c.PublicKey,
		Flags:         webauthn.CredentialFlags{UserVerified: true, BackupEligible: c.BackupEligible},
		Authenticator: webauthn.Authenticator{SignCount: c.SignCount},
	}
	for _, t := range c.Transports {
		out.Transport = append(out.Transport, protocol.AuthenticatorTransport(t))
	}
	return out
}

func fromWebAuthn(c *webauthn.Credential) store.PasskeyCredential {
	out := store.PasskeyCredential{
		ID:             c.ID,
		PublicKey:      c.PublicKey,
		Transports:     []string{},
		SignCount:      c.Authenticator.SignCount,
		BackupEligible: c.Flags.BackupEligible,
	}
	for _, t := range c.Transport {
		out.Transports = append(out.Transports, string(t))
	}
	return out
}

type passkeyOptionsReq struct {
	Ticket string `json:"ticket"`
}

type passkeyOptionsRes struct {
	Email   string `json:"email,omitempty"` // the account that gets a new passkey, missing for a login
	Options any    `json:"options"`         // publicKey for navigator.credentials.create or get
}

// POST /v1/passkey/options
func (s *Server) handlePasskeyOptions(w http.ResponseWriter, r *http.Request) {
	var req passkeyOptionsReq
	if err := s.decodeJSON(w, r, &req); err != nil {
		return
	}
	res, err := s.openPasskeyChallenge(r.Context(), auth.HashToken(req.Ticket))
	if errors.Is(err, store.ErrPasskeyFlowInvalid) {
		s.writeError(w, http.StatusNotFound, passkeyLinkUsed)
		return
	}
	if err != nil {
		s.Log.Error("failed to create passkey challenge", "error", err)
		s.writeError(w, http.StatusInternalServerError, "internal")
		return
	}
	s.writeJSON(w, http.StatusOK, res)
}

// openPasskeyChallenge makes a new challenge every time, the one before is void then
func (s *Server) openPasskeyChallenge(ctx context.Context, ticketHash []byte) (passkeyOptionsRes, error) {
	flow, err := s.Store.OpenPasskeyFlow(ctx, ticketHash)
	if err != nil {
		return passkeyOptionsRes{}, err
	}
	res, session, err := s.passkeyChallenge(ctx, flow)
	if err != nil {
		return passkeyOptionsRes{}, err
	}
	raw, err := json.Marshal(session)
	if err != nil {
		return passkeyOptionsRes{}, err
	}
	return res, s.Store.SetPasskeySession(ctx, flow.ID, raw)
}

func (s *Server) passkeyChallenge(ctx context.Context, flow store.PasskeyFlow) (passkeyOptionsRes, *webauthn.SessionData, error) {
	if flow.AccountID == nil {
		login, session, err := s.Cfg.Passkeys.BeginDiscoverableLogin()
		if err != nil {
			return passkeyOptionsRes{}, nil, err
		}
		return passkeyOptionsRes{Options: login.Response}, session, nil
	}

	user, err := s.Store.PasskeyUser(ctx, *flow.AccountID)
	if err != nil {
		return passkeyOptionsRes{}, nil, err
	}
	existing, err := s.Store.ListPasskeys(ctx, *flow.AccountID)
	if err != nil {
		return passkeyOptionsRes{}, nil, err
	}
	exclude := make([]protocol.CredentialDescriptor, 0, len(existing))
	for _, p := range existing {
		c := toWebAuthn(p.Credential)
		exclude = append(exclude, c.Descriptor())
	}
	creation, session, err := s.Cfg.Passkeys.BeginRegistration(passkeyUser{PasskeyUser: user},
		webauthn.WithExclusions(exclude), // no second one on the same authenticator
		webauthn.WithCredentialParameters(webauthn.CredentialParametersRecommendedL3()))
	if err != nil {
		return passkeyOptionsRes{}, nil, err
	}
	return passkeyOptionsRes{Email: user.Email, Options: creation.Response}, session, nil
}

type passkeyFinishReq struct {
	Ticket     string          `json:"ticket"`
	Credential json.RawMessage `json:"credential"`
}

type passkeyFinishRes struct {
	Redirect string `json:"redirect"`
}

// POST /v1/passkey/finish: the challenge is used up by this, right or wrong
func (s *Server) handlePasskeyFinish(w http.ResponseWriter, r *http.Request) {
	var req passkeyFinishReq
	if err := s.decodeJSONLimit(w, r, &req, maxPasskeyBody); err != nil {
		return
	}
	code, codeHash := auth.NewToken()
	flow, err := s.checkPasskeyAnswer(r.Context(), auth.HashToken(req.Ticket), req.Credential, codeHash)
	if errors.Is(err, store.ErrPasskeyFlowInvalid) {
		s.writeError(w, http.StatusNotFound, passkeyLinkUsed)
		return
	}
	var refused errPasskeyRefused
	if errors.As(err, &refused) {
		// the reason only goes to the log, there it tells a wrong origin in the config from a wrong passkey
		s.Log.Warn("passkey refused", "reason", refused.reason)
		s.Metrics.IncAuth("passkey_fail")
		s.writeError(w, http.StatusUnauthorized, passkeyRefused)
		return
	}
	if err != nil {
		s.Log.Error("failed to check passkey", "error", err)
		s.writeError(w, http.StatusInternalServerError, "internal")
		return
	}
	// always this machine and never a host out of the request, so the code cannot be sent elsewhere
	redirect := fmt.Sprintf("http://127.0.0.1:%d/?code=%s&state=%s", flow.RedirectPort, code, flow.State)
	s.writeJSON(w, http.StatusOK, passkeyFinishRes{Redirect: redirect})
}

// errPasskeyRefused is a wrong answer of the browser, any other error is our problem
type errPasskeyRefused struct{ reason string }

func (e errPasskeyRefused) Error() string { return e.reason }

func (s *Server) checkPasskeyAnswer(ctx context.Context, ticketHash, answer, codeHash []byte) (store.PasskeyFlow, error) {
	flow, err := s.Store.AnswerPasskeyFlow(ctx, ticketHash)
	if err != nil {
		return flow, err
	}
	var session webauthn.SessionData
	if err := json.Unmarshal(flow.Session, &session); err != nil {
		return flow, err
	}
	if flow.AccountID == nil {
		return flow, s.finishPasskeyLogin(ctx, flow, session, answer, codeHash)
	}
	return flow, s.finishPasskeyRegistration(ctx, flow, session, answer, codeHash)
}

func (s *Server) finishPasskeyLogin(ctx context.Context, flow store.PasskeyFlow, session webauthn.SessionData, answer, codeHash []byte) error {
	parsed, err := protocol.ParseCredentialRequestResponseBytes(answer)
	if err != nil {
		return errPasskeyRefused{"not a passkey answer"} // the error quotes the body
	}
	passkey, user, err := s.Store.PasskeyByCredentialID(ctx, parsed.RawID)
	if errors.Is(err, store.ErrNotFound) {
		return errPasskeyRefused{"unknown passkey"}
	}
	if err != nil {
		return err
	}
	// the library compares the user handle in the answer with the one of the account the passkey is on
	owner := func(_, _ []byte) (webauthn.User, error) {
		return passkeyUser{user, []webauthn.Credential{toWebAuthn(passkey.Credential)}}, nil
	}
	if _, _, err := s.Cfg.Passkeys.ValidatePasskeyLogin(owner, session, parsed); err != nil {
		return errPasskeyRefused{err.Error()}
	}
	err = s.Store.ApprovePasskeyLogin(ctx, flow.ID, passkey.ID, parsed.Response.AuthenticatorData.Counter, codeHash, passkeyCodeTTL)
	if errors.Is(err, store.ErrPasskeyCounter) {
		return errPasskeyRefused{err.Error()}
	}
	return err
}

func (s *Server) finishPasskeyRegistration(ctx context.Context, flow store.PasskeyFlow, session webauthn.SessionData, answer, codeHash []byte) error {
	parsed, err := protocol.ParseCredentialCreationResponseBytes(answer)
	if err != nil {
		return errPasskeyRefused{"not a passkey answer"}
	}
	user, err := s.Store.PasskeyUser(ctx, *flow.AccountID)
	if err != nil {
		return err
	}
	credential, err := s.Cfg.Passkeys.CreateCredential(passkeyUser{PasskeyUser: user}, session, parsed)
	if err != nil {
		return errPasskeyRefused{err.Error()}
	}
	return s.Store.ApprovePasskeyRegistration(ctx, flow.ID, fromWebAuthn(credential), codeHash, passkeyCodeTTL)
}

// --- redeem ---

type passkeyRedeem struct {
	Code     string `json:"code"`
	Verifier string `json:"code_verifier"`
}

func (p passkeyRedeem) hashes() (code, challenge []byte) {
	return auth.HashToken(p.Code), auth.HashToken(p.Verifier) // S256 is the same plain sha256
}

// POST /v1/auth/passkey/redeem
func (s *Server) handlePasskeyLoginRedeem(w http.ResponseWriter, r *http.Request) {
	var req passkeyRedeem
	if err := s.decodeJSON(w, r, &req); err != nil {
		return
	}
	code, challenge := req.hashes()
	token, tokenHash := auth.NewToken()
	err := s.Store.RedeemPasskeyLogin(r.Context(), code, challenge, tokenHash, enrollmentTTL)
	if errors.Is(err, store.ErrPasskeyFlowInvalid) {
		s.Metrics.IncAuth("passkey_fail")
		s.writeError(w, http.StatusUnauthorized, passkeyRefused)
		return
	}
	if err != nil {
		s.Log.Error("failed to redeem passkey login", "error", err)
		s.writeError(w, http.StatusInternalServerError, "internal")
		return
	}
	s.Metrics.IncAuth("passkey_login")
	s.writeJSON(w, http.StatusOK, loginPasswordRes{EnrollmentToken: token, ExpiresAt: time.Now().Add(enrollmentTTL)})
}

type addPasskeyReq struct {
	passkeyRedeem
	Name string `json:"name"`
}

type passkeyRes struct {
	ID        int64      `json:"id"`
	Name      string     `json:"name"`
	CreatedAt time.Time  `json:"created_at"`
	LastUsed  *time.Time `json:"last_used,omitempty"`
}

func newPasskeyRes(p store.Passkey) passkeyRes {
	return passkeyRes{ID: p.ID, Name: p.Name, CreatedAt: p.CreatedAt, LastUsed: p.LastUsed}
}

// POST /v1/passkeys: the session has to be on the account the registration was started for
func (s *Server) handleAddPasskey(w http.ResponseWriter, r *http.Request) {
	accountID, ok := AccountFromContext(r.Context())
	if !ok {
		s.writeUnauthorized(w)
		return
	}
	var req addPasskeyReq
	if err := s.decodeJSON(w, r, &req); err != nil {
		return
	}
	name, ok := cleanDeviceName(req.Name)
	if !ok {
		s.writeError(w, http.StatusBadRequest, "name must be 2..64 characters")
		return
	}

	code, challenge := req.hashes()
	p, err := s.Store.RedeemPasskeyRegistration(r.Context(), accountID, code, challenge, name, maxPasskeys)
	switch {
	case errors.Is(err, store.ErrPasskeyFlowInvalid):
		s.writeError(w, http.StatusBadRequest, passkeyRefused)
	case errors.Is(err, store.ErrPasskeyLimit):
		s.writeTooManyPasskeys(w)
	case errors.Is(err, store.ErrPasskeyExists):
		s.writeError(w, http.StatusConflict, "this passkey is already in use")
	case err != nil:
		s.Log.Error("failed to add passkey", "error", err)
		s.writeError(w, http.StatusInternalServerError, "internal")
	default:
		s.Metrics.IncAuth("passkey_add")
		s.writeJSON(w, http.StatusCreated, newPasskeyRes(p))
	}
}

// --- list, rename, delete ---

// GET /v1/passkeys
func (s *Server) handleListPasskeys(w http.ResponseWriter, r *http.Request) {
	accountID, ok := AccountFromContext(r.Context())
	if !ok {
		s.writeUnauthorized(w)
		return
	}
	passkeys, err := s.Store.ListPasskeys(r.Context(), accountID)
	if err != nil {
		s.Log.Error("failed to list passkeys", "error", err)
		s.writeError(w, http.StatusInternalServerError, "internal")
		return
	}
	out := make([]passkeyRes, 0, len(passkeys))
	for _, p := range passkeys {
		out = append(out, newPasskeyRes(p))
	}
	s.writeJSON(w, http.StatusOK, map[string]any{"passkeys": out})
}

func (s *Server) passkeyIDFromPath(w http.ResponseWriter, r *http.Request) (accountID, id int64, ok bool) {
	accountID, ok = AccountFromContext(r.Context())
	if !ok {
		s.writeUnauthorized(w)
		return 0, 0, false
	}
	id, err := strconv.ParseInt(r.PathValue("id"), 10, 64)
	if err != nil || id <= 0 {
		s.writeError(w, http.StatusBadRequest, "invalid passkey id")
		return 0, 0, false
	}
	return accountID, id, true
}

// writePasskeyChange answers a rename or delete
func (s *Server) writePasskeyChange(w http.ResponseWriter, err error) bool {
	if errors.Is(err, store.ErrNotFound) {
		s.writeError(w, http.StatusNotFound, "unknown passkey")
		return false
	}
	if err != nil {
		s.Log.Error("failed to change passkey", "error", err)
		s.writeError(w, http.StatusInternalServerError, "internal")
		return false
	}
	w.WriteHeader(http.StatusNoContent)
	return true
}

// PATCH /v1/passkeys/{id}
func (s *Server) handleRenamePasskey(w http.ResponseWriter, r *http.Request) {
	accountID, id, ok := s.passkeyIDFromPath(w, r)
	if !ok {
		return
	}
	var req renameDeviceReq
	if err := s.decodeJSON(w, r, &req); err != nil {
		return
	}
	name, ok := cleanDeviceName(req.Name)
	if !ok {
		s.writeError(w, http.StatusBadRequest, "name must be 2..64 characters")
		return
	}
	s.writePasskeyChange(w, s.Store.RenamePasskey(r.Context(), accountID, id, name))
}

type deletePasskeyReq struct {
	Password string `json:"password"`
}

// DELETE /v1/passkeys/{id}: whoever knows the password can still log in with it, so the last passkey
// may go too. devices that logged in with it stay, they have their own key
func (s *Server) handleDeletePasskey(w http.ResponseWriter, r *http.Request) {
	accountID, id, ok := s.passkeyIDFromPath(w, r)
	if !ok {
		return
	}
	var req deletePasskeyReq
	if err := s.decodeJSON(w, r, &req); err != nil {
		return
	}
	if _, ok := s.verifyAccountPassword(w, r, accountID, req.Password); !ok {
		return
	}
	if s.writePasskeyChange(w, s.Store.DeletePasskey(r.Context(), accountID, id)) {
		s.Metrics.IncAuth("passkey_delete")
	}
}
