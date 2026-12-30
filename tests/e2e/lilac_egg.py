#!/usr/bin/env python3
"""The bundled Lilac egg with the real Lilac release: its install script in its install
image, then its startup command in its own image, until it listens. Needs Docker and
the internet.

    python3 tests/e2e/lilac_egg.py
"""
import json
import os
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
egg = json.load(open(os.path.join(ROOT, "crates/panel/eggs/minecraft/lilac.json")))
install = egg["scripts"]["installation"]
env = {v["env_variable"]: v["default_value"] for v in egg["variables"]} | {"SERVER_PORT": "25577", "STARTUP": egg["startup"], "HOME": "/home/container"}
envs = [x for k, v in env.items() for x in ("-e", f"{k}={v}")]
done = json.loads(egg["config"]["startup"])["done"]
work = tempfile.mkdtemp()
files, script = os.path.join(work, "files"), os.path.join(work, "install.sh")
os.mkdir(files)
open(script, "w").write(install["script"].replace("\r\n", "\n"))
subprocess.run(["docker", "run", "--rm", "-v", f"{files}:/mnt/server", "-v", f"{work}:/mnt/install:ro", *envs, install["container"], install["entrypoint"], "/mnt/install/install.sh"], check=True)
subprocess.run(["docker", "run", "--rm", "-v", f"{files}:/files", install["container"], "chown", "-R", "1000:1000", "/files"], check=True)


def starts(image):
    subprocess.run(["docker", "rm", "-f", "lilac-egg"], capture_output=True)
    subprocess.run(["docker", "run", "-d", "-i", "--name", "lilac-egg", "--user", "1000:1000", "-v", f"{files}:/home/container", *envs, image], check=True, stdout=subprocess.DEVNULL)
    log, ok = "", False
    for _ in range(30):
        time.sleep(1)
        r = subprocess.run(["docker", "logs", "lilac-egg"], capture_output=True, text=True)
        log, ok = r.stdout + r.stderr, done in r.stdout + r.stderr
        running = subprocess.run(["docker", "inspect", "-f", "{{.State.Running}}", "lilac-egg"], capture_output=True, text=True).stdout.strip() == "true"
        if ok or not running:
            break
    subprocess.run(["docker", "rm", "-f", "lilac-egg"], capture_output=True)
    print(f"--- {image}: {'starts' if ok else 'does not start'}\n{log.strip()}\n")
    return ok


# Another image to compare with can be given on the command line.
for other in sys.argv[1:]:
    starts(other)
failed = [i for i in egg["docker_images"].values() if not starts(i)]
sys.exit(f"does not start in {failed}" if failed else 0)
