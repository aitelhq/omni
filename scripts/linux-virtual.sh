#!/usr/bin/env bash
# Run only inside the virtual-input container with a disposable in-memory home.
set -euo pipefail
test ! -e /dev/snd
test -f /.dockerenv
umask 077
export HOME=$(mktemp -d)
cd "$HOME"
export XDG_RUNTIME_DIR=$HOME
export OMNI_HOME=$HOME/state OMNI_KEY_FILE=$HOME/key
pulseaudio -n --daemonize --exit-idle-time=-1 --log-target=file:$HOME/pulse.log -L module-native-protocol-unix -L 'module-null-sink sink_name=virtual rate=48000 channels=2' || { cat pulse.log; exit 1; }
echo 'pcm.!default { type pulse device "virtual.monitor" hint.description "Virtual test input" }' >.asoundrc
omni-capture inputs
omni init
omni keygen "$HOME/key"
omni pair virtual --library temp --token-file "$HOME/device"
openssl req -newkey rsa:2048 -nodes -x509 -days 1 -subj /CN=localhost -addext basicConstraints=critical,CA:FALSE -addext subjectAltName=IP:127.0.0.1 -keyout "$HOME/leaf.key" -out "$HOME/leaf.pem" 2>/dev/null
echo "{\"listen\":\"127.0.0.1:8787\",\"tls\":{\"certificate\":\"$HOME/leaf.pem\",\"private_key\":\"$HOME/leaf.key\"}}" >state/config.json
omni server &
sleep .5
{ sleep 3; echo pause; sleep .6; echo resume; sleep 3; echo stop; } | timeout 24 omni-capture record --endpoint wss://127.0.0.1:8787/v1/upload --ca "$HOME/leaf.pem" --directory "$HOME/queue" --token-file "$HOME/device" 2>&1 |tee receipt
grep -q 'PAUSED' receipt
# Require nonzero progress in both runs, even if PulseAudio starts late.
awk '/RECORDING .*pause/ {run++} /RECORDING .*frames=[1-9]/ {seen[run]=1}
     END {exit !(seen[1] && seen[2])}' receipt
test "$(grep -c 'RECORDING | pause' receipt)" -eq 2
grep -Eq 'acknowledged=[1-9][0-9]* pending=0 lost_us=0' receipt
