#!/usr/bin/env bash
set -euo pipefail
# Show changes introduced by merges while traversing every parent.
exec "$1" git --redact --no-banner --log-opts="--full-history --no-renames --diff-merges=first-parent $2"
