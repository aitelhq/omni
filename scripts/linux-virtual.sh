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
start_audio() {
    pulseaudio -n --daemonize --exit-idle-time=-1 --log-target="file:$HOME/pulse.log" \
        -L module-native-protocol-unix \
        -L "module-null-sink sink_name=${1:-virtual} rate=48000 channels=2" || { cat pulse.log; exit 1; }
}
start_audio
echo 'pcm.!default { type pulse device "virtual.monitor" hint.description "Virtual test input" }' >.asoundrc
omni-capture inputs
omni init
omni keygen "$HOME/key"
omni pair virtual --library temp --token-file "$HOME/device"
openssl req -newkey rsa:2048 -nodes -x509 -days 1 -subj /CN=localhost -addext basicConstraints=critical,CA:FALSE -addext subjectAltName=IP:127.0.0.1 -keyout "$HOME/leaf.key" -out "$HOME/leaf.pem" 2>/dev/null
echo "{\"listen\":\"127.0.0.1:8787\",\"tls\":{\"certificate\":\"$HOME/leaf.pem\",\"private_key\":\"$HOME/leaf.key\"}}" >state/config.json
omni server &
sleep .5
record() {
    timeout -k 2 18 omni-capture record --endpoint wss://127.0.0.1:8787/v1/upload \
        --ca "$HOME/leaf.pem" --directory "$HOME/queue" --token-file "$HOME/device" "$@"
}
# Only this disposable PulseAudio socket is affected. A denied source
# must not start capturing from a fallback input or retry silently.
socket="$XDG_RUNTIME_DIR/pulse/native"
test -S "$socket"
chmod 000 "$socket"
code=0
record --seconds 2 </dev/null >denied 2>&1 || code=$?
chmod 600 "$socket"
cat denied
test "$code" = 1
! grep -Eq 'frames=[1-9]|acknowledged=[1-9]' denied || exit 1
echo 'PASS denied audio socket'

# Force a queue smaller than one callback. A failure must be visible
# and include the lost duration even though no packet reached the server.
code=0
record --seconds 5 --capacity 1 </dev/null >full 2>&1 || code=$?
cat full
test "$code" = 1
grep -q 'Interrupted' full
grep -Eq 'acknowledged=0 pending=0 lost_us=[1-9]' full

{ sleep 3; echo pause; sleep .6; echo resume; sleep 3; echo stop; } | record 2>&1 | tee receipt
grep -q 'PAUSED' receipt
# Require nonzero progress in both runs, even if PulseAudio starts late.
awk '/RECORDING .*pause/ {run++} /RECORDING .*frames=[1-9]/ {seen[run]=1}
     END {exit !(seen[1] && seen[2])}' receipt
test "$(grep -c 'RECORDING | pause' receipt)" -eq 2
grep -Eq 'acknowledged=[1-9][0-9]* pending=0 lost_us=0' receipt

# Remove the audio service while the worker is reading. Even if the driver
# blocks on teardown, the application must exit itself before timeout does.
record --seconds 12 >interrupted 2>&1 &
pid=$!
for _ in {1..70}; do
    grep -q 'frames=[1-9]' interrupted && break
    sleep .1
done
grep -q 'frames=[1-9]' interrupted
pulseaudio --kill
code=0
wait "$pid" || code=$?
cat interrupted
test "$code" = 1
grep -q 'Interrupted' interrupted
grep -q 'STOPPED' interrupted
test "$(grep -c 'RECORDING | pause' interrupted)" = 1
grep -Eq 'acknowledged=[1-9][0-9]* pending=0 lost_us=0' interrupted

# Only a new, explicit recording request may take input again.
sleep 1
start_audio replacement
sed -i 's/virtual.monitor/replacement.monitor/' .asoundrc
{ sleep 3; echo stop; } | record 2>&1 | tee restarted
grep -Eq 'acknowledged=[1-9][0-9]* pending=0 lost_us=0' restarted
