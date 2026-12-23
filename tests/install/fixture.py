"""Rilis HTTPS lokal dengan arsip, checksum, dan kegagalan yang dapat dikendalikan."""
import hashlib
import http.server
import io
import os
from pathlib import Path
import ssl
import subprocess
import sys
import tarfile
import time
import zipfile


def fixture(root, target, version, scenario):
    windows = target.endswith("windows-msvc")
    name = f"nonius-{version}-{target}.{'zip' if windows else 'tar.gz'}"
    path = root / name
    if scenario == "archive":
        path.write_bytes(b"invalid archive")
    elif windows:
        binary = root / "nonius-fixture.exe"
        source = root / "nonius-fixture.rs"
        source.write_text(f'fn main() {{ if std::env::args().nth(1).as_deref() == Some("--version") {{ println!("nonius {version}"); }} }}')
        subprocess.run(["rustc", str(source), "-o", str(binary)], check=True)
        with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            archive.write(binary, "nonius.exe")
    else:
        program = f'#!/bin/sh\ncase "$1" in --version) echo "nonius {version}" ;; setup) exit 0 ;; esac\n'.encode()
        with tarfile.open(path, "w:gz") as archive:
            member = tarfile.TarInfo("nonius")
            member.mode, member.size = 0o755, len(program)
            archive.addfile(member, io.BytesIO(program))
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    if scenario == "checksum":
        digest = "0" * 64
    (root / "SHA256SUMS").write_text(f"{digest}  {name}\n", encoding="ascii")
    return name


def serve(root, name, version, scenario):
    config = root / "openssl.cnf"
    config.write_text("""[req]
distinguished_name = distinguished_name
x509_extensions = extensions
prompt = no
[distinguished_name]
CN = localhost
[extensions]
subjectAltName = @subject_alt_names
[subject_alt_names]
DNS.1 = localhost
IP.1 = 127.0.0.1
""", encoding="ascii")
    key = root / "key.pem"
    subprocess.run([
        "openssl", "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(key),
    ], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    subprocess.run([
        "openssl", "req", "-x509", "-key", str(key), "-nodes", "-days", "1",
        "-config", str(config), "-out", str(root / "cert.pem"),
    ], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_HEAD(self):
            self.respond(False)

        def do_GET(self):
            self.respond(True)

        def respond(self, write_body):
            prefix, _, asset = self.path.rpartition("/")
            if prefix not in ("/releases/latest/download", f"/releases/download/v{version}"):
                self.send_error(404)
                return
            if (asset not in ("SHA256SUMS", name) or scenario == "404" or
                    (asset == name and prefix == "/releases/latest/download")):
                self.send_error(404)
                return
            if asset == name and scenario == "redirect":
                self.send_response(302)
                self.send_header("Location", "http://127.0.0.1:1/unsafe")
                self.end_headers()
                return
            data = (root / asset).read_bytes()
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            if write_body and asset == name and scenario == "disconnect":
                self.wfile.write(data[:10])
            elif write_body:
                if asset == name and scenario == "slow":
                    time.sleep(10)
                try:
                    self.wfile.write(data)
                except OSError:
                    pass

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(root / "cert.pem", root / "key.pem")
        server.socket = context.wrap_socket(server.socket, server_side=True)
        (root / "port").write_text(str(server.server_port))
        server.serve_forever()


if __name__ == "__main__":
    directory, triple, version, scenario = sys.argv[1:]
    root = Path(directory)
    root.mkdir(parents=True, exist_ok=True)
    name = fixture(root, triple, version, scenario)
    if os.environ.get("NONIUS_FIXTURE_LOCAL") != "1":
        serve(root, name, version, scenario)
