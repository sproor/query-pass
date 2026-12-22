#!/usr/bin/env bash
# Stands in for ssh in tests. The name of the host says what goes wrong. Every start adds a line
# with the process id to a file next to this script, or next to the link it was started through.
dir=$(dirname "$0")
echo "$$" >>"$dir/starts"
starts=$(wc -l <"$dir/starts")
destination=${*: -1}
while [[ $1 != -L ]]; do shift; done
port=$(cut -d: -f2 <<<"$2")

listen() { # listen <seconds>
    exec python3 -c '
import socket, sys, time
server = socket.create_server(("127.0.0.1", int(sys.argv[1])))
time.sleep(float(sys.argv[2]))' "$port" "$1"
}

fail() {
    printf '%s\r\n' "$@" >&2
    exit 255
}

case $destination in
    works*) listen 60 ;;
    forwards*)
        # A real tunnel, only without encryption and without another computer.
        exec python3 -c '
import socket, sys, threading
port, host, target = sys.argv[1:]
def copy(source, sink):
    while data := source.recv(65536):
        sink.sendall(data)
    sink.shutdown(socket.SHUT_WR)
server = socket.create_server(("127.0.0.1", int(port)))
while True:
    near, _ = server.accept()
    far = socket.create_connection((host, int(target)))
    for pair in ((near, far), (far, near)):
        threading.Thread(target=copy, args=pair, daemon=True).start()' \
            "$port" "$(cut -d: -f3 <<<"$2")" "$(cut -d: -f4 <<<"$2")"
        ;;
    slow*) sleep 0.5 && listen 60 ;;
    dies*) listen 0.3 ;;
    taken-once*) ((starts > 1)) && listen 60 ;;&
    taken*) fail "bind [127.0.0.1]:$port: Address already in use" \
        "channel_setup_fwd_listener_tcpip: cannot listen to port: $port" \
        "Could not request local forwarding." ;;
    stolen*)
        # Another program listens on the port, ssh does not.
        python3 -c '
import socket, sys, time
server = socket.create_server(("127.0.0.1", int(sys.argv[1])))
time.sleep(1)' "$port" 2>/dev/null &
        sleep 0.6
        fail "bind [127.0.0.1]:$port: Address already in use"
        ;;
    forward-of-user*)
        # A `LocalForward` of the user, whose port another ssh has.
        printf '%s\r\n' "bind [127.0.0.1]:3307: Address already in use" \
            "channel_setup_fwd_listener_tcpip: cannot listen to port: 3307" \
            "Could not request local forwarding." >&2
        listen 60
        ;;
    held-once*)
        ((starts > 1)) && listen 60
        # It goes on although it has no forward.
        printf '%s\r\n' "bind [127.0.0.1]:$port: Address already in use" \
            "channel_setup_fwd_listener_tcpip: cannot listen to port: $port" >&2
        exec sleep 60
        ;;
    unknown*) fail "No ED25519 host key is known for $destination and you have requested strict checking." \
        "Host key verification failed." ;;
    changed*) fail "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @" \
        "Host key verification failed." ;;
    denied*) fail "app_user@$destination: Permission denied (publickey)." ;;
    *) fail "ssh: Could not resolve hostname $destination: Name or service not known" ;;
esac
