# AIME
Yet another AI SaaS project. Made for the Check24 CodeClub Mentorship.

AIME is the best and most secure way to add a knowlageable to your existing job / company. It interfaces directly with your mail (and more maybe). All your data gets stored on a client local rag database. The server never stores anything, except a fully encrypted backup for multi-device use if you opt in. For now, the server does the compute but has a strict no logging policy (some usage data will be tracked for billing but no sensible data will be reconstructable).

### Goals:
- A all knowing agent you can use for your projects
- Automatic reply suggestions using
- Prompt Injection Scanning and PII
- FHE Embedding for full data safety (later)
- Completly client stored data approach

### Stack:
- Backend:
    - Golang with cgo + Postgres
- Frontend:
    - Tauri + React SPA (vite, tailwind, shadcn/ui)
- Deployed using Ansible and Docker Compose

### Layout:
- `deployables/backend` - Go API (see its go.mod, module path stays `github.com/rapierxbox/aime/backend`)
- `deployables/frontend` - Tauri + React app
- `deploy/` - docker compose stack, caddy, prometheus, grafana
- `ansible/` - server provisioning + deploy playbook

### Getting Started:
Install https://taskfile.dev
run *task* to see all commands
run *task setup* to setup everything


### Deploy
a push to `dev` deploys to the int server, see `.github/workflows/deploy.yml`. the server builds the images itself. prod is switched off in the Taskfile for now.

needed in the github settings under actions:
- secret `WG_CONFIG`: the whole wg-quick config of the ci peer with its line breaks, including `Address` and `AllowedIPs`
- secret `SSH_PRIVATE_KEY`: key of the user deploy on the server
- secret `ANSIBLE_VAULT_PASS`: password of `ansible/inventory/group_vars/all/vault.yml`
- variable `SSH_KNOWN_HOSTS`: host key of the server. to set it: `gh variable set SSH_KNOWN_HOSTS --body "slowpi $(ssh slowpi cat /etc/ssh/ssh_host_ed25519_key.pub | cut -d' ' -f1,2)"`

the server needs a 64 bit debian or ubuntu, ssh for the user deploy and sudo without password.
`task deploy:int` does the same from your machine. it uses your ssh config for the host slowpi and your vault password in `ansible/.vault-pass`, and checks the host key against your own known_hosts.

### Auth
the auth conists of two main parts, both of which are pq. passkeys are an extra way to log in and are not, see below.
#### master backup key
this is a on device generated 128bit key used for encrypting your backups. this is never send in any way to the server.
you can transfer it to other devices via a qr code. 24 words or via your icloud keychain. if possible its encryptet in storage via biometrics.
#### devices sessions and enrollment
do enroll a new device you can create a enrollment token. its single use and has a short ttl. it can be generated via account password, a passkey, a qr from another device or a mail link. then you generate a public and private keypair on your device. you then enroll your device using the public key and a enrollment token. 
when you then want to pull a backup or use a encoding endpoint you can use your public key with your device id to generate a session token by generating a challange and solving it with your sk. its also possible to disable some login methods for more security. 

#### passkeys
a passkey is one more way to get a enrollment token, no email or password needed. everything after that (device key, sessions) stays the same and stays pq.
the passkey itself is not pq: phones, windows hello and security keys sign with es256, eddsa or rs256. who can break these with a quantum computer one day could log in as you, but could not read your backups, those need the master backup key.

browsers only use a passkey on the domain it was made for, so the app opens `/v1/passkey` of the server in your browser. the browser hands a one time code back to the app over 127.0.0.1, and that code only works together with a secret that never left the app (like oauth with pkce). adding or deleting a passkey needs the password. the password always keeps working, so losing a passkey locks nobody out.

its off until the server has a domain with https and these two are set (`aime.passkey` in ansible, or the env of the backend):
- `PASSKEY_RP_ID`: the domain, like `aime.example.com`. passkeys are bound to it for good, with another one all of them are useless
- `PASSKEY_ORIGINS`: where the browser reaches the server, like `https://aime.example.com`. comma separated, the app opens the first one

### Billing
1 Credit = 1000000 uCredits (microcredits)(uC). all prices are in uC per 1000 input tokens. the charge happens after inferance so the account balance can be negative. then the next call will jsut not work