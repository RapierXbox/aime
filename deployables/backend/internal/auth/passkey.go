package auth

import (
	"errors"
	"fmt"
	"net"
	"net/url"
	"strings"
	"time"

	"github.com/go-webauthn/webauthn/protocol"
	"github.com/go-webauthn/webauthn/webauthn"
)

// PasskeyTimeout is how long the browser and the server wait for the user
const PasskeyTimeout = 5 * time.Minute

// NewRelyingParty checks the passkey config. rpID is the domain passkeys are bound to for good: another
// one makes every existing passkey useless. origins are where the login page is served, the first one
// is what the app opens
func NewRelyingParty(rpID string, origins []string) (*webauthn.WebAuthn, error) {
	if rpID != strings.ToLower(rpID) || strings.ContainsAny(rpID, "/:@ ") || net.ParseIP(rpID) != nil ||
		(rpID != "localhost" && !strings.Contains(rpID, ".")) {
		return nil, fmt.Errorf("PASSKEY_RP_ID invalid: %q (need a lower case domain like aime.example.com, no scheme, port or ip)", rpID)
	}
	for _, origin := range origins {
		if err := checkOrigin(rpID, origin); err != nil {
			return nil, fmt.Errorf("PASSKEY_ORIGINS invalid: %q %w", origin, err)
		}
	}

	timeout := webauthn.TimeoutConfig{Enforce: true, Timeout: PasskeyTimeout}
	rp, err := webauthn.New(&webauthn.Config{
		RPID:          rpID,
		RPDisplayName: "AIME",
		RPOrigins:     origins,
		AuthenticatorSelection: protocol.AuthenticatorSelection{
			ResidentKey:        protocol.ResidentKeyRequirementRequired, // a login does not ask for the email
			RequireResidentKey: protocol.ResidentKeyRequired(),
			UserVerification:   protocol.VerificationRequired,
		},
		AttestationPreference: protocol.PreferNoAttestation,
		Timeouts:              webauthn.TimeoutsConfig{Login: timeout, Registration: timeout},
		// some password managers answer extensions nobody asked for. none is used here
		ExtensionsUnsolicitedOutputPolicy: protocol.UnsolicitedOutputPolicyIgnore,
	})
	if err != nil {
		return nil, fmt.Errorf("PASSKEY_RP_ID or PASSKEY_ORIGINS invalid: %w", err)
	}
	return rp, nil
}

// checkOrigin: a browser only offers passkeys on https, or on localhost, and only for its own domain
func checkOrigin(rpID, origin string) error {
	u, err := url.Parse(origin)
	if err != nil || u.Host == "" || origin != u.Scheme+"://"+u.Host || origin != strings.ToLower(origin) {
		return errors.New("(need a lower case origin like https://aime.example.com, without a path)")
	}
	host := u.Hostname()
	if u.Scheme != "https" && (u.Scheme != "http" || host != "localhost") {
		return errors.New("(needs https, browsers do not offer passkeys without it. only localhost may be http)")
	}
	if host != rpID && !strings.HasSuffix(host, "."+rpID) {
		return fmt.Errorf("(is not on the domain of PASSKEY_RP_ID %s)", rpID)
	}
	return nil
}
