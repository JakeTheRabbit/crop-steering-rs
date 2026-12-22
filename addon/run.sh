#!/bin/sh
# Reads the add-on's options, then leaves root behind.
set -eu
options=/data/options.json

# Only a plain "false" turns shadow off.
if [ "$(jq -r '.shadow' "$options")" = "false" ]; then
    CROP_STEERING_SHADOW=false
else
    CROP_STEERING_SHADOW=true
fi
RUST_LOG=$(jq -r '.log_level // "info"' "$options")
export CROP_STEERING_SHADOW RUST_LOG
echo "Crop Steering (Rust), commit $(cat /etc/crop-steering-commit), shadow: $CROP_STEERING_SHADOW"

chown -R app /data
exec setpriv --reuid=app --regid=app --init-groups --no-new-privs crop-steering
