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

#### https
the stack itself has no https. caddy answers plain http on the wireguard ip, and the way of a request is: client, https proxy (not in this repo), caddy, backend. what that proxy has to do:
- end https and pass everything on to `http://<wireguard ip>:80`, with all headers. `.github/scripts/proxy/nginx.conf` is an example that ci runs
- add the address of the client to `X-Forwarded-For` (nginx: `$proxy_add_x_forwarded_for`) or replace the header with it, as a plain address without brackets. never pass on only what the client sent. `X-Forwarded-Proto` should be set too, nothing reads it yet
- hand answers on while they come in (nginx: `proxy_buffering off`). `/v1/chat` streams its answer and sends a sign of life every 15 seconds
- let backups through: bodies up to 5000 MB (`aime.backup.max_mb`), handed on while they come in and not collected first (nginx: `proxy_request_buffering off`), no time limit below 2 hours for a whole request and none below 2 minutes for an answer. the app gives up after 2 minutes without progress
- never cache `/v1`

then put its address into `trusted_proxies: ["..."]` under `aime_host` in the `host_vars` of the server, the way caddy sees it: `remote_ip` in `docker logs aime-caddy-1`. without it the login limit and the one for new accounts count everybody behind the proxy as one person, so all users together can only make 20 accounts a day. only the proxy itself belongs in there, a whole network is refused, since caddy believes these hosts whatever address they say.

two more things need the https address: release builds of the app (`AIME_API_URL=https://...` when building, see `deployables/frontend/.env.example`) and passkeys, which also belong to that domain for good (`aime.passkey`, see below).

#### backups of the server
postgres is dumped every night to `/var/backups/aime`, the last 14 days stay (`aime.postgres.dump_dir`, `dump_keep_days`). `docker ps` says that `aime-db-dump-1` is unhealthy when there is no new one. to go back to one, on the server:

`sudo /opt/aime/deploy/db-dump/restore.sh /var/backups/aime/aime-<day>.dump`

the api is away for a few seconds. the database from before is kept under another name, the script prints it, and with that name instead of a dump it goes back. backups that users made after the dump are not in it, and the backend deletes files it does not know when it starts, going back does not bring them back. to keep them copy the files first:

`sudo cp -a /var/lib/docker/volumes/aime_backup-data/_data /var/backups/aime-backup-files`

nothing of this leaves the server yet: the dumps and the volume `aime_backup-data` with the encrypted backups are on the same disk as the database. without a copy on another machine a broken disk takes everything.

`vault_postgres_password` and `vault_grafana_admin_password` are only set when the volumes are new. to change one later, first change it in the running container (`docker exec -it aime-db-1 psql -U aime -c '\password'`, `docker exec -it aime-grafana-1 grafana cli admin reset-admin-password <new one>`), then in the vault and deploy.

### Auth
the auth conists of two main parts, both of which are pq. passkeys are an extra way to log in and are not, see below.
#### master backup key
this is a on device generated 128bit key used for encrypting your backups. this is never send in any way to the server.
you can transfer it to other devices via 12 words or a qr code with these words. it is stored in the keyring of your system. icloud keychain and biometrics are not built yet.

an account can store 5 GB, all its backups together (`aime.backup.account_cap_gb`, or `BACKUP_ACCOUNT_CAP_GB` for the backend, 0 = no limit), no matter how many credits it has. the app never deletes a backup on its own: when there is no space left it says so, and the user picks an old one to delete. accounts that are above the limit keep everything, they only cannot upload.
#### devices sessions and enrollment
do enroll a new device you can create a enrollment token. its single use and has a short ttl. it can be generated via account password, a passkey or another device that is logged in. a mail link is not built yet, there is no mail server. then you generate a public and private keypair on your device. you then enroll your device using the public key and a enrollment token. 
when you then want to pull a backup or use a encoding endpoint you can use your public key with your device id to generate a session token by generating a challange and solving it with your sk. login methods cannot be disabled yet.

#### passkeys
a passkey is one more way to get a enrollment token, no email or password needed. everything after that (device key, sessions) stays the same and stays pq.
the passkey itself is not pq: phones, windows hello and security keys sign with es256, eddsa or rs256. who can break these with a quantum computer one day could log in as you, but could not read your backups, those need the master backup key.

browsers only use a passkey on the domain it was made for, so the app opens `/v1/passkey` of the server in your browser. the browser hands a one time code back to the app over 127.0.0.1, and that code only works together with a secret that never left the app (like oauth with pkce). adding or deleting a passkey needs the password. the password always keeps working, so losing a passkey locks nobody out.

its off until the server has a domain with https and these two are set (`aime.passkey` in ansible, or the env of the backend):
- `PASSKEY_RP_ID`: the domain, like `aime.example.com`. passkeys are bound to it for good, with another one all of them are useless
- `PASSKEY_ORIGINS`: where the browser reaches the server, like `https://aime.example.com`. comma separated, the app opens the first one

### Billing
1 Credit = 1000000 uCredits (microcredits)(uC). embedding and reranking are priced in uC per 1000 input tokens. the charge happens after inferance so the account balance can be negative. then the next call will jsut not work
language models are different, see below: there the credits are taken before the call and the balance cannot go below zero through them

there is no way to buy credits yet. so the int server does not check the balance (`aime.billing.enforce: false`), everything is booked all the same and a balance below zero has no consequences there.
new accounts start with 250 credits (`aime.billing.start_credits`, or `START_CREDITS` for the backend, 0 by default). they are booked as an entry of their own in `usage_events`, so a balance is always the sum of its entries (minus what is on hold for a chat call that runs right now). enough to index about 20000 mails and to search for a while:
- embedding costs 0.02 credits per 1000 tokens and a mail has at most 512 tokens, so 20000 mails cost at most 20000 * 512 / 1000 * 0.02 = 205 credits
- the other 45 credits are for 4400 new mails of full length. a search is only the few words of the query, 1000 of them cost less than 1 credit
- when the server changes its embedding model all mail is indexed again, and costs the same again

nobody checks whether an email address is real, so one person can make many accounts and gets the credits each time. to keep that small one address (an ipv6 /64) can make 20 accounts a day (`aime.billing.signups_per_day`, or `SIGNUPS_PER_DAY` for the backend, 0 = no limit). the backend counts in memory, a restart starts over.

to give somebody credits by hand, on the server (100 credits here, `INSERT 0 1` means it worked, `INSERT 0 0` that there is no such account):
```
docker exec -i aime-db-1 psql -U aime aime << 'EOF'
WITH a AS (
  UPDATE accounts SET balance_microcredits = balance_microcredits + 100 * 1000000
  WHERE email = 'somebody@example.com' RETURNING id
)
INSERT INTO usage_events (account_id, kind, model, backend, quantity, unit, cost_microcredits)
SELECT id, 'credits', '', '', 100 * 1000000, 'microcredits', -100 * 1000000 FROM a;
EOF
```

### Language models
the server can pass chat calls on to a language model with one key of ours, and the users pay with their credits. its off until it is set up, `/v1/chat` and `/v1/models` answer 501 then. in the app it is one of the places a chat can get its model from.
- `GET /v1/models`: names, prices, limits, `tools`: true if the model can call tools, and `external`: true if the text leaves our server. the app has to ask before it sends mail there
- `POST /v1/chat`: `{"model": "standard", "system": "...", "messages": [{"role": "user", "content": "..."}], "max_tokens": 1000, "stream": true}`. `system`, `max_tokens` and `stream` can be left out, user and assistant take turns
- the answer has `message`, `stop_reason` (`end`, `tool_use`, `max_tokens`, `context_full`, `refusal` or `other`) and `usage` with the cost. with `stream` it comes as server sent events: `text` for every part, then `done` with the rest or `error`. use it for everything long, without it nothing is sent until the answer is complete and a proxy may give up. after a `refusal` throw away the text that came before

`model` is a name of ours, so what is behind it can change without an update of the app. questions and answers are never logged or stored.

#### tools
the app runs the tools itself, the server only passes on what they are, the calls of the model and the results. up to 64 in `"tools": [{"name": "read_mail", "description": "...", "input_schema": {json schema}}]`.
`content` of a message can then be a list of blocks too, in the order the model wrote them:
- `{"type": "text", "text": "..."}`
- `{"type": "thinking", "text": "...", "signature": "..."}` and `{"type": "redacted_thinking", "data": "..."}`: from the assistant, send them back exactly as they came
- `{"type": "tool_call", "id": "...", "name": "read_mail", "input": {}}`: from the assistant
- `{"type": "tool_result", "id": "...", "content": "...", "is_error": false}`: from the user, before any text. every call needs exactly one in the next message

a request with tools or with blocks gets more events: `thinking` (only to show it), `tool_start` when the model begins to write a call and `block` for every complete block except text. without `stream` the `content` of the answer is a list as soon as there is more than text. a request with only plain texts gets only text back.
run the calls only if `stop_reason` is `tool_use`, with every other one the last call may be cut off. a chat with many results gets long, see `max_body_kb` and `account_per_minute` below.

#### with claude
make a key in the claude console and give it a monthly spend limit there too. put it into the vault (`ansible-vault edit inventory/group_vars/all/vault.yml` in `ansible/`):
```
vault_llm_api_keys:
  claude: sk-ant-...
```
and the rest into `aime_group` or `aime_host`:
```
llm:
  backends:
    claude: {type: anthropic, user_profiles: true}
  models:
    standard:
      backend: claude
      model: claude-opus-5-6
      effort: medium # how much it thinks: low, medium, high, xhigh, max
      # tools: false # if the model cannot call tools, a request with tools is a 400 then
      context_tokens: 1000000
      max_tokens: 8192 # longest answer, thinking included
      input_price: 400000000 # uC per million tokens
      output_price: 2000000000
      cache_read_price: 20000000
      cache_write_price: 500000000
```
without ansible it is the same as json in `LLM_BACKENDS`, `LLM_MODELS` and `LLM_API_KEYS`, see `deployables/backend/.env.example`. this model keeps what is sent to it for 30 days at anthropic, that belongs into the privacy policy.

`user_profiles` tells anthropic which calls belong to the same account, so it can block one bad user and not our whole key. it is off if you leave it out. every account gets a random id there with its first call, no address and no name, and it is deleted there about 15 minutes after the account.
- the key has to be allowed to make profiles (developer role or higher). if it is not, the calls work but go out without one, and the log says `chat call goes out without a user profile`
- if anthropic bans or restricts a profile, the calls of that account answer 403, they are never sent without it
- a profile that was deleted over there stays stored and the calls answer 502. delete its row in `llm_profiles` and the next call makes a new one
- the ids belong to the organization of the key. for a key of another one give the backend another name too, or every call fails
- after copying a database to another server run `DELETE FROM llm_profiles;` in the copy. otherwise accounts deleted there lose their profile here
- take a backend out only when its deleted accounts are cleaned up, the server cannot delete profiles without its key

a credit has no value in money yet, so decide first what one is worth. then a price is: dollars per million tokens / dollars per credit * 1000000, plus whatever you want on top. the example says 1 credit = 1 cent and nothing on top: claude takes 4 $ for a million input tokens, 4 / 0.01 * 1000000 = 400000000. output is 20 $, reading from the cache 0.20 $ and writing to it 5 $.
new accounts can spend their start credits on this too, with these prices 250 credits are 2.50 $ of real money for everybody who signs up.

#### with an own server
everything that speaks the chat completions format works, like llama.cpp, vllm or ollama. for llama.cpp in a container next to the stack:
```
docker run -d --name llama --restart unless-stopped --network aime_default -v /opt/models:/models:ro \
  ghcr.io/ggml-org/llama.cpp:server -m /models/model.gguf --host 0.0.0.0 --port 8080 -c 16384 -np 2
```
```
llm:
  backends:
    own: {type: openai, url: "http://llama:8080/v1", external: false}
  models:
    small: {backend: own, model: any, context_tokens: 8192, max_tokens: 1024, input_price: 0, output_price: 0, cache_read_price: 0, cache_write_price: 0}
```
`-c` is shared by the calls at once (`-np`), so each of the two has 8192 here. tools need a model with a chat template for them, and vllm also `--enable-auto-tool-choice` and a `--tool-call-parser`. set `tools: false` for a model that cannot do it. `external: false` says the server is ours, only then plain http and a price of 0 are allowed. a key is optional. several backends and models can be used at the same time.

#### what a call can cost
these limits work without `aime.billing.enforce` too, because a call spends real money:
- before the call the most it can cost is taken from the balance: every byte of the question as one token, for tools and their calls some more because every model writes them down differently, and all of `max_tokens`. what was not used comes back afterwards. not enough credits is a 402 and nothing is sent
- per day (utc) an account can spend `account_day_credits: 100`, all together `day_credits: 1000` and `month_credits: 10000`. with the prices above that is 1 $, 10 $ and 100 $. if your credit is worth more, make them smaller
- `account_concurrency: 2` calls at once and `account_per_minute: 10` per account, `concurrency: 16` for the server, `max_body_kb: 128`, `timeout: 10m`

the numbers of the backend are what is booked in the end, as `llm` in `usage_events`. if it does not say them, or breaks in the middle of an answer, the part that is not known is booked as the most it can be. an error before the answer costs nothing.
who hangs up pays for the whole answer: the server reads it to the end, because only there the real numbers are. calls that were lost in a crash or a restart are booked with everything that was on hold, up to 20 minutes later. if the call was not sent to the model yet, the credits on hold are given back instead.
