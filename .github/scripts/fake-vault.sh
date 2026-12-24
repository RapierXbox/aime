#!/usr/bin/env bash
# replaces the encrypted vault with dummy values, so ansible runs in ci without any secret.
# the passwords are awkward on purpose, they have to survive .env, compose and postgres
set -euo pipefail
[[ ${CI:-} == true ]] || { echo "only for ci, it overwrites your vault and .vault-pass"; exit 1; }
cd "$(dirname "$0")/../../ansible"
cat > inventory/group_vars/all/vault.yml << 'EOF'
vault_postgres_password: 'p@ss/w#rd$x:%41''q"z b'
vault_grafana_admin_password: 'gr@f$ana''1'
EOF
echo unused > .vault-pass
