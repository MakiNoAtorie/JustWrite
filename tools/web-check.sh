#!/bin/sh
# Starts justwrite-web on a free port with an empty data folder and checks the page, the token
# the service worker, the icon and calls that need a cloud or a project.  Run: tools/web-check.sh  (builds the debug binary)
set -e
cd "$(dirname "$0")/.."
cargo build --quiet --bin justwrite-web
data=$(mktemp -d)
port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
JUSTWRITE_DATA="$data" target/debug/justwrite-web --listen "127.0.0.1:$port" > "$data/out" 2>&1 &
server=$!
trap 'kill $server 2>/dev/null || true; rm -rf "$data"' EXIT
for _ in 1 2 3 4 5 6 7 8 9 10; do grep -q http "$data/out" && break; sleep 0.3; done
token=$(sed -n 's|.*http://[^/]*/\([0-9a-f]*\)/.*|\1|p' "$data/out")
base="http://127.0.0.1:$port/$token"
fail() { echo "FAIL: $1"; exit 1; }

echo "address: $(cat "$data/out")"
[ ${#token} -eq 32 ] || fail "no token in the address"
curl -s "$base/" | grep -q '<title>' || fail "the page"
curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/0123456789abcdef0123456789abcdef/" | grep -q 404 || fail "a wrong token is not 404"
curl -s -o /dev/null -w '%{http_code}' "$base/fonts/LibertinusSerif-Regular.otf" | grep -q 200 || fail "the font"
curl -s -D - -o /dev/null "$base/sw.js" | grep -qi 'content-type: application/javascript' || fail "the service worker"
curl -s -D - -o /dev/null "$base/icon.png" | grep -qi 'content-type: image/png' || fail "the icon"
projects=$(curl -s -X POST -d '{}' "$base/api/projects")
echo "projects: $projects"
echo "$projects" | grep -q '"error":"Cloud: connect' || fail "projects before connecting"
tree=$(curl -s -X POST -d '{}' "$base/api/tree")
echo "tree: $tree"
[ "$tree" = '{"error":"No project is open"}' ] || fail "tree with no project"
# A raw request; prints the status line, or "dropped".
raw() { python3 -c 'import socket, sys
s = socket.create_connection(("127.0.0.1", int(sys.argv[1])), timeout=5)
s.sendall(sys.argv[2].encode().decode("unicode_escape").encode())
try: line = s.recv(200).decode().split("\r\n")[0]
except ConnectionResetError: line = ""
print(line or "dropped")' "$port" "$1"; }
big='Content-Length: 1000000000000000\r\n\r\n'
[ "$(raw "POST /x HTTP/1.1\r\n$big")" = "HTTP/1.1 404 Not Found" ] || fail "a huge body with no token is not 404"
[ "$(raw "POST /$token/api/tree HTTP/1.1\r\n$big")" = dropped ] || fail "a huge body is not dropped"
curl -s -X POST -d '{}' "$base/api/tree" | grep -q 'No project is open' || fail "the server after a huge body"
curl -s -o /dev/null -w '%{http_code}' -H 'Transfer-Encoding: chunked' -X POST -d '{}' "$base/api/tree" | grep -q 411 || fail "a chunked body is not 411"
found=$(curl -s -X POST -d '{"query":"x"}' "$base/api/find")
echo "find: $found"
[ "$found" = '{"error":"No project is open"}' ] || fail "find with no project"
# A project of this machine opens with no cloud, as the projects list shows it.
python3 tools/gen_bench_jw.py --sizes 3000 --out "$data/web/projects" > /dev/null
curl -s -X POST -d '{"name":"bench_3k.jw"}' "$base/api/open" | grep -q '^{"ok":\[' || fail "open a project of this machine"
written=$(curl -s -X POST -d '{"text":"x"}' "$base/api/write")
echo "write: $written"
echo "$written" | grep -q '^{"error":"The call has no “id”"}' || fail "write with no id"
curl -s -X POST -d '{"query":"the"}' "$base/api/find" | grep -q '^{"ok":\[{"id"' || fail "find in the project"
kill $server
wait $server 2>/dev/null || true
echo "web check: passed"
