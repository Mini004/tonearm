"""Tests, builds and packs Tonearm. With --publish it becomes the newest release on GitHub.

Raise the version in Cargo.toml and commit first. Notes for the release: --notes "What is new".
"""
import argparse, glob, os, re, subprocess, sys, zipfile

REPO, ZIP = "Mini004/tonearm", "share/Tonearm.zip"
READ_ME = """TONEARM

A player for Spotify Premium, YouTube and SoundCloud. A private project, not made or supported by Spotify,
YouTube or SoundCloud.

YOU NEED
- Windows 10 or 11 (64 bit)
- Spotify Premium, your own account

START
1. Unpack the whole zip into a folder of its own, for example Documents\\Tonearm, not into Program Files.
   Do not start it from inside the zip.
2. Open Tonearm.exe. Windows may warn about an unknown app, because it is not signed.
3. Tonearm shows the steps to connect Spotify. They take about five minutes, and you do them once.
   If Windows asks about the network, allow private networks. Otherwise your phone does not find Tonearm.

GOOD TO KNOW
- Tonearm updates itself. You can switch that off under Settings, "Tray and updates".
- YouTube: searching needs your own free key from Google. The YouTube page in Tonearm shows how to get it.
- Closing the window keeps the music playing. Quit is in the icon beside the clock.

NEVER SEND ANYONE THE FOLDER "data" beside Tonearm.exe. Your logins are in it.

REMOVE
Switch off "Start with Windows" if it is on, quit Tonearm and delete the folder.
"""
WEBVIEW = """Copyright (C) Microsoft Corporation. All rights reserved.

Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
following conditions are met:

   * Redistributions of source code must retain the above copyright notice, this list of conditions and the following
     disclaimer.
   * Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following
     disclaimer in the documentation and/or other materials provided with the distribution.
   * The name of Microsoft Corporation, or the names of its contributors may not be used to endorse or promote products
     derived from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT
LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF
THE POSSIBILITY OF SUCH DAMAGE."""


def run(*args, **more):
    # Low priority: other programs on this PC come first.
    return subprocess.run(args, check=True, text=True, encoding="utf-8", creationflags=subprocess.IDLE_PRIORITY_CLASS, **more)


def out(*args):
    return run(*args, stdout=subprocess.PIPE).stdout.strip()


def licenses():
    """The licence texts of everything that is inside the program."""
    folder = glob.glob(os.path.expanduser("~/.cargo/registry/src/*/"))[0]
    texts, bare = {WEBVIEW: ["Microsoft WebView2Loader.dll"]}, []
    for line in sorted(set(out("cargo", "tree", "-e", "normal", "--prefix", "none", "-f", "{p}|{l}").splitlines())):
        package, _, kind = line.partition("|")
        name, version = package.split()[:2]
        if name == "tonearm":
            continue
        crate = f"{name}-{version[1:]}"
        path = next(p for p in (folder + crate, "vendor/" + name) if os.path.isdir(p))
        files = [f for f in os.listdir(path) if re.match(r"(?i)(licen[cs]e|copying|notice|unlicense)", f) and os.path.isfile(f"{path}/{f}")]
        if not files:
            bare.append(f"{crate}: {kind.replace(' (*)', '')}")
        for f in files:
            with open(f"{path}/{f}", encoding="utf-8", errors="replace") as t:
                texts.setdefault(t.read().strip(), []).append(crate)
    head = "Tonearm contains these free libraries.\n\nWithout a licence file of their own:\n" + "\n".join(bare) + "\n"
    return head + "".join(f"\n{'=' * 80}\n{', '.join(who)}\n{'=' * 80}\n\n{t}\n" for t, who in texts.items())


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--publish", action="store_true")
    a.add_argument("--notes", default="")
    a = a.parse_args()
    os.chdir(os.path.dirname(os.path.abspath(__file__)))
    with open("Cargo.toml", encoding="utf-8") as f:
        version = re.search(r'^version = "(\d+\.\d+\.\d+)"', f.read(), re.M)[1]
    if a.publish:
        if out("git", "status", "--porcelain") or out("git", "branch", "--show-current") != "main":
            sys.exit("Commit everything on the branch main first.")
        if f"v{version}" in out("gh", "release", "list", "-R", REPO, "--json", "tagName"):
            sys.exit(f"{version} is already published. Raise the version in Cargo.toml.")

    build = subprocess.Popen(["cargo", "build", "--release", "-j", "3"], creationflags=subprocess.IDLE_PRIORITY_CLASS)
    run("cargo", "test", "-j", "3", "--", "--include-ignored")
    if build.wait():
        sys.exit("The build failed.")
    with open("target/release/tonearm.exe", "rb") as f:
        exe = f.read()
    user = os.environ["USERNAME"].lower().encode()
    if user in exe.lower() or "webview2loader" in out("objdump", "-p", "target/release/tonearm.exe").lower():
        sys.exit("The program names the user of this PC or needs WebView2Loader.dll beside it.")
    os.makedirs("share", exist_ok=True)
    with zipfile.ZipFile(ZIP, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        z.writestr("Tonearm/Tonearm.exe", exe)
        z.writestr("Tonearm/Read me first.txt", READ_ME.replace("\n", "\r\n"))
        z.writestr("Tonearm/Licenses.txt", licenses().replace("\n", "\r\n"))
    print(f"{ZIP} holds Tonearm {version}")

    if a.publish:
        run("git", "push", "origin", "main")
        notes = f"{a.notes}\n\nNew here? Download **Tonearm.zip**, unpack it and open `Tonearm.exe`. Tonearm updates itself."
        run("gh", "release", "create", f"v{version}", ZIP, "-R", REPO, "--target", "main", "--title", f"Tonearm {version}", "--notes", notes.strip())


main()
