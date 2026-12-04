#!/usr/bin/env python3
"""Drive the P0-S6 spike on an X11 display and record what works.

Starts the app, talks to it over stdin/stdout (`EVT {json}` lines), and uses real X input
(xdotool), the X clipboard (xclip) and screenshots (ImageMagick `import`) to check: offline
load, the bridge, focus between GPUI and the page, the clipboard, and overlay z-order.

  ./check-x11.py --binary /path/to/p0-s6-gpui-webview [--xvfb] [--wm openbox] [--offline] [--out results.json]

--xvfb starts its own Xvfb; --offline runs the app with no network (`unshare -n`, needs root
or user namespaces). IME is not checked: it needs a real input method session.
"""

import argparse
import json
import os
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time

WINDOW_TITLE = "P0-S6 gpui-webview"


class App:
    def __init__(self, argv, env):
        self.proc = subprocess.Popen(
            argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, text=True, bufsize=1
        )
        self.events = []
        self.lock = threading.Lock()
        self.new = queue.Queue()
        self.stderr = []
        threading.Thread(target=self._read, daemon=True).start()
        threading.Thread(target=self._read_err, daemon=True).start()

    def _read(self):
        for line in self.proc.stdout:
            if line.startswith("EVT "):
                try:
                    event = json.loads(line[4:])
                except json.JSONDecodeError:
                    continue
                with self.lock:
                    self.events.append(event)
                self.new.put(event)

    def _read_err(self):
        for line in self.proc.stderr:
            self.stderr.append(line.rstrip())

    def send(self, command):
        self.proc.stdin.write(command + "\n")
        self.proc.stdin.flush()

    def mark(self):
        with self.lock:
            return len(self.events)

    def since(self, mark):
        with self.lock:
            return list(self.events[mark:])

    def wait_for(self, pred, timeout=10.0, mark=0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            for event in self.since(mark):
                if pred(event):
                    return event
            if self.proc.poll() is not None:
                return None
            time.sleep(0.05)
        return None


def run(*argv, input=None, timeout=10):
    return subprocess.run(argv, input=input, capture_output=True, text=True, timeout=timeout)


def xdo(*args):
    run("xdotool", *args)


def pixel(png, x, y):
    out = run("convert", png, "-format", f"%[pixel:p{{{x},{y}}}]", "info:").stdout.strip()
    return out


def is_red(color):
    # ImageMagick prints srgb(255,0,0) or "red".
    return color in ("red", "srgb(255,0,0)") or color.startswith("srgb(255,0,0")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True)
    parser.add_argument("--xvfb", action="store_true")
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--wm", help="window manager to start first, e.g. openbox (none by default)")
    parser.add_argument("--out", default="results.json")
    parser.add_argument("--shots", default=tempfile.mkdtemp(prefix="p0s6-shots-"))
    args = parser.parse_args()

    for tool in ("xdotool", "xclip", "xwininfo", "import", "convert"):
        if not shutil.which(tool):
            sys.exit(f"missing tool: {tool}")

    env = dict(os.environ)
    xvfb = None
    if args.xvfb:
        display = ":97"
        xvfb = subprocess.Popen(["Xvfb", display, "-screen", "0", "1280x800x24", "-nolisten", "tcp"])
        env["DISPLAY"] = display
        os.environ["DISPLAY"] = display
        time.sleep(1.5)
    wm = None
    if args.wm:
        wm = subprocess.Popen([args.wm], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(1.5)

    argv = [args.binary]
    if args.offline:
        argv = ["unshare", "-n", "--"] + argv
    results = {"display": env.get("DISPLAY"), "wm": args.wm, "offline_namespace": args.offline, "checks": {}}
    checks = results["checks"]

    def record(name, ok, **detail):
        checks[name] = {"ok": ok, **detail}
        print(f"{'SKIP' if ok is None else 'PASS' if ok else 'FAIL'} {name} {json.dumps(detail)[:300]}", flush=True)

    app = App(argv, env)
    try:
        start = app.wait_for(lambda e: e.get("kind") == "start", 30)
        ready = app.wait_for(lambda e: e.get("type") == "ready", 60)
        if not ready:
            record("load", False, stderr=app.stderr[-30:])
            return
        resources = ready.get("resources", [])
        requests = [e for e in app.since(0) if e.get("src") == "protocol"]
        record(
            "load",
            ready["href"].startswith("robsidian://") and all(r.startswith("robsidian://") for r in resources),
            href=ready["href"], resources=len(resources), protocol_requests=len(requests),
            not_found=[e["uri"] for e in requests if e["status"] != 200], gpui_fast=start and start.get("gpui_fast"),
            ua=ready.get("ua"),
        )

        # Window and layout.
        wid = run("xdotool", "search", "--sync", "--name", WINDOW_TITLE, timeout=20).stdout.split()[0]
        # xwininfo, not `xdotool getwindowgeometry`: under a reparenting WM xdotool's Y is off.
        info = run("xwininfo", "-id", wid).stdout
        wx = int(info.split("Absolute upper-left X:")[1].split()[0])
        wy = int(info.split("Absolute upper-left Y:")[1].split()[0])
        m = app.mark()
        app.send("layout")
        layout = app.wait_for(lambda e: e.get("kind") == "layout", 5, m)
        scale = layout["scale"]
        bx, by, bw, bh = layout["gpui_box"]
        vx, vy, vw, vh = layout["webview"]
        box_pt = (wx + int((bx + 40) * scale), wy + int((by + bh / 2) * scale))
        web_pt = (wx + int((vx + vw / 2) * scale), wy + int((vy + vh * 0.6) * scale))
        panel_pt = (wx + int(100 * scale), wy + int(400 * scale))
        results["layout"] = {"window": [wx, wy], **layout}
        time.sleep(1.0)

        # Bridge.
        m = app.mark()
        app.send("open")
        opened = app.wait_for(lambda e: e.get("type") == "opened", 10, m)
        record("bridge.rust_to_js_open", bool(opened), len=opened and opened.get("len"))
        m = app.mark()
        app.send("ping 200")
        report = app.wait_for(lambda e: e.get("kind") == "ping-report", 30, m)
        record("bridge.round_trip_200", bool(report) and report["count"] == 200, **(report or {}))
        for direction in ("blob-to-js", "blob-to-rust"):
            m = app.mark()
            app.send(f"{direction} 1048576")
            blob = app.wait_for(lambda e: e.get("kind") == direction, 30, m)
            record(f"bridge.{direction}_1MiB", bool(blob) and blob["size"] == 1048576, **(blob or {}))

        def keys_from(events, src_kind):
            return [e for e in events if e.get("kind") == src_kind or e.get("type") == src_kind]

        def type_and_collect(text=None, key=None, settle=1.0):
            m = app.mark()
            if text:
                xdo("type", "--delay", "60", text)
            if key:
                xdo("key", "--delay", "60", key)
            time.sleep(settle)
            events = app.since(m)
            return {
                "gpui_box_keys": [e["key"] for e in keys_from(events, "box-key")],
                "gpui_keystrokes": [(e["key"], e["focus"]) for e in keys_from(events, "keystroke")],
                "page_keys": [e["key"] for e in keys_from(events, "key")],
                "page_changed": [e.get("text") for e in keys_from(events, "changed")][-1:],
                "gpui_actions": [e["action"] for e in keys_from(events, "action")],
                "page_shortcuts": [e["key"] for e in keys_from(events, "shortcut")],
            }

        def click(pt):
            xdo("mousemove", str(pt[0]), str(pt[1]))
            time.sleep(0.2)
            xdo("click", "1")
            time.sleep(0.6)

        def point(pt):
            xdo("mousemove", str(pt[0]), str(pt[1]))
            time.sleep(0.4)

        def only(r, side, keys):
            """Keys reached exactly one side: the GPUI box or the page."""
            other = "page_keys" if side == "gpui_box_keys" else "gpui_box_keys"
            return r[side] == keys and not r[other]

        # Focus. Each check starts from a click, so one failure does not leak into the next.
        click(box_pt)
        r = type_and_collect("abc")
        record("focus.click_gpui_then_type", only(r, "gpui_box_keys", ["a", "b", "c"]), **r)

        click(web_pt)
        xdo("key", "ctrl+End")
        r = type_and_collect("xyz")
        changed = (r["page_changed"] or [""])[0] or ""
        record("focus.click_page_then_type", changed.endswith("xyz") and not r["gpui_box_keys"], **r)

        point(panel_pt)
        r = type_and_collect("q")
        record("focus.page_keeps_keys_with_pointer_over_gpui", only(r, "page_keys", ["q"]), **r)

        click(box_pt)
        point(web_pt)
        r = type_and_collect("w")
        record("focus.gpui_keeps_keys_with_pointer_over_page", only(r, "gpui_box_keys", ["w"]), **r)

        for where, pt in (("pointer_over_gpui", panel_pt), ("pointer_over_page", web_pt)):
            click(box_pt)
            point(pt)
            app.send("focus-web")
            time.sleep(0.8)
            r = type_and_collect("p")
            record(f"focus.code_moves_focus_to_page.{where}", only(r, "page_keys", ["p"]), **r)

        for where, pt in (("pointer_over_gpui", panel_pt), ("pointer_over_page", web_pt)):
            click(web_pt)
            point(pt)
            app.send("focus-gpui")
            time.sleep(0.8)
            r = type_and_collect("g")
            record(f"focus.code_moves_focus_to_gpui_from_page.{where}", only(r, "gpui_box_keys", ["g"]), **r)

        # A second click into the page while it already has the keyboard, ten times.
        outcomes = []
        for i in range(10):
            click(box_pt)
            click(web_pt)
            first = type_and_collect("r", settle=0.6)
            click((web_pt[0] + 10 + i, web_pt[1] + 10))
            second = type_and_collect("s", settle=0.6)
            outcomes.append({"first_to_page": first["page_keys"] == ["r"], "second_to_page": second["page_keys"] == ["s"],
                             "second_gpui": second["gpui_keystrokes"]})
        kept = sum(o["second_to_page"] for o in outcomes)
        record("focus.second_click_on_page_keeps_keys", kept == 10, kept=kept, of=10,
               first_click_ok=sum(o["first_to_page"] for o in outcomes),
               lost_to=[o["second_gpui"] for o in outcomes if not o["second_to_page"]][:3])

        click(box_pt)
        r = type_and_collect(key="ctrl+shift+p")
        record("shortcut.gpui_focused", r["gpui_actions"] == ["palette"] and not r["page_keys"], **r)

        click(web_pt)
        r = type_and_collect(key="ctrl+shift+p")
        record(
            "shortcut.page_focused_forwarded_by_page",
            r["page_shortcuts"] == ["mod-shift-p"] and r["gpui_actions"] == ["palette"],
            **r,
        )

        # Overlay z-order: the red GPUI box crosses from the panel into the webview.
        click(box_pt)
        ox, oy, ow, oh = layout["overlay"]
        over_panel = (wx + int((ox + 30) * scale), wy + int((oy + oh / 2) * scale))
        over_page = (wx + int((ox + ow - 30) * scale), wy + int((oy + oh / 2) * scale))
        for state in ("on", "off"):
            app.send(f"overlay {state}")
            time.sleep(1.0)
            shot = os.path.join(args.shots, f"overlay-{state}.png")
            run("import", "-window", "root", shot, timeout=20)
            colors = {"over_panel": pixel(shot, *over_panel), "over_page": pixel(shot, *over_page)}
            results[f"overlay_{state}_pixels"] = colors
            print(f"overlay {state}: {colors} ({shot})", flush=True)
        on = results["overlay_on_pixels"]
        record("overlay.drawn_over_gpui_panel", is_red(on["over_panel"]), **on)
        record("overlay.drawn_over_webview", is_red(on["over_page"]), **on)
        app.send("overlay on")

        # Clipboard. GPUI's own read of a page copy can hang the app, so it runs last.
        def page_text():
            m = app.mark()
            app.send("get-text")
            e = app.wait_for(lambda e: e.get("type") == "text", 5, m)
            return e and e["text"]

        def clip_out():
            return run("xclip", "-o", "-selection", "clipboard").stdout

        def clip_in(text):
            subprocess.Popen(["xclip", "-i", "-selection", "clipboard"], stdin=subprocess.PIPE, text=True).communicate(text)
            time.sleep(0.5)

        def focus_page():
            # From GPUI first: a click on a page that already has the keyboard can lose it.
            click(box_pt)
            click(web_pt)

        def paste_into_page():
            focus_page()
            xdo("key", "ctrl+End")
            r = type_and_collect(key="ctrl+v")
            return (r["page_changed"] or [""])[0] or "", r

        token = "FROM-XCLIP-7311"
        clip_in(token)
        text, r = paste_into_page()
        record("clipboard.system_to_page_paste", token in text, **r)

        token = "FROM-GPUI-4242"
        app.send(f"gpui-write-clipboard {token}")
        time.sleep(0.5)
        system = clip_out()
        record("clipboard.gpui_write_to_system", system == token, got=system[:40])
        text, r = paste_into_page()
        record("clipboard.gpui_write_to_page_paste", token in text, **r)

        focus_page()
        xdo("key", "ctrl+a")
        time.sleep(0.3)
        xdo("key", "ctrl+c")
        time.sleep(0.8)
        expected = page_text()
        system = clip_out()
        record("clipboard.page_copy_to_system", system == expected, chars=len(system), expected=len(expected or ""))

        if sys.platform.startswith("linux"):
            m = app.mark()
            app.send("gtk-read-clipboard")
            got = app.wait_for(lambda e: e.get("kind") == "gtk-read-clipboard", 15, m)
            record("clipboard.page_copy_to_host_gtk_read", bool(got) and got.get("text") == expected,
                   ms=got and got.get("ms"))

        m = app.mark()
        app.send("gpui-read-clipboard")
        got = app.wait_for(lambda e: e.get("kind") == "gpui-read-clipboard", 20, m)
        record("clipboard.page_copy_to_gpui_read", bool(got) and got.get("text") == expected,
               ms=got and got.get("ms"), hung=got is None and app.proc.poll() is None)
        if got is None:
            # The GPUI thread is stuck; check whether a copy elsewhere frees it.
            clip_in("RELEASE")
            late = app.wait_for(lambda e: e.get("kind") == "gpui-read-clipboard", 10, m)
            results["gpui_read_after_owner_change"] = late

        record("ime", None, note="not checked: needs a real input method session")
    finally:
        try:
            app.send("quit")
            app.proc.wait(timeout=8)
        except Exception:
            app.proc.kill()
        if wm:
            wm.terminate()
        if xvfb:
            xvfb.terminate()
        results["stderr_tail"] = app.stderr[-40:]
        results["page_errors"] = [e for e in app.events if e.get("type") == "error"]
        with open(args.out, "w") as f:
            json.dump(results, f, indent=2)
        print(f"wrote {args.out}; screenshots in {args.shots}")


if __name__ == "__main__":
    main()
