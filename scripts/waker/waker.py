#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""Wake-ups at 08:00, 13:01, 18:02, 23:03 Asia/Shanghai. Python 2.7/3 stdlib (CentOS 7 compatible).

Inspired by weidwonder/claude-waker. Uses the official CLI directly, as the
desktop's accounts::ping does; no SDK dependency or copied login credentials.
"""
from __future__ import print_function

import calendar
import datetime
import getpass
import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

ROOT = os.environ.get("CLAUDETILE_WAKER_DATA", "/var/lib/claudetile-waker")
CLI = "/opt/claudetile-waker/claude"
AGY = "/opt/claudetile-waker/agy"
AGY_MODEL = "gemini-4-hydrogen-low"
PROXY = "http://127.0.0.1:17898"
CRON = "/etc/cron.d/claudetile-waker"
OFFSET = 8 * 3600
# Beijing (hour, minute) of each run. A 5-hour window starts on the whole hour, so a run just after
# the previous reset keeps resets at 13:00/18:00/23:00/04:00; each run is one minute later than the one
# before so that reset has surely happened. None after 04:00: the long gap keeps 08:00 fixed.
SLOTS = ((8, 0), (13, 1), (18, 2), (23, 3))


def read_json(name):
    try:
        with open(os.path.join(ROOT, name)) as stream:
            return json.load(stream)
    except (IOError, ValueError):
        return {}


def write_json(name, value):
    fd, path = tempfile.mkstemp(prefix=".waker-", dir=ROOT)
    try:
        with os.fdopen(fd, "w") as stream:
            json.dump(value, stream)
            stream.write("\n")
        getattr(os, "replace", os.rename)(path, os.path.join(ROOT, name))
    finally:
        if os.path.exists(path):
            os.unlink(path)


def starts(now):
    midnight = int((now + OFFSET) // 86400) * 86400 - OFFSET
    return [midnight + d * 86400 + h * 3600 + m * 60 for d in (0, 1) for h, m in SLOTS]


def slot(now):
    # Short retries only (5 minutes). Never catch up late/after a reboot and shift the window.
    return next((s for s in starts(now) if s <= now < s + 300), None)


def next_at(now):
    return min(s for s in starts(now) if s > now)


def iso_seconds(value):
    match = re.match(r"^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)(?:\.\d+)?(Z|[+-]\d\d:\d\d)$", value or "")
    if not match:
        raise ValueError("Invalid reset time")
    stamp = calendar.timegm(datetime.datetime.strptime(match.group(1), "%Y-%m-%dT%H:%M:%S").timetuple())
    zone = match.group(2)
    if zone != "Z":
        offset = (int(zone[1:3]) * 60 + int(zone[4:6])) * 60
        stamp -= offset if zone[0] == "+" else -offset
    return stamp


def session_reset(usage):
    for item in usage.get("limits") or []:
        if item.get("kind") == "session":
            return iso_seconds(item["resets_at"]) if item.get("resets_at") else 0
    window = usage.get("five_hour")
    if isinstance(window, dict):
        return iso_seconds(window["resets_at"]) if window.get("resets_at") else 0
    if "five_hour" in usage and window is None:
        return 0
    raise ValueError("Unknown usage schema")


def token_valid(token):
    return bool(re.match(r"^sk-ant-oat[A-Za-z0-9_.-]+$", token or ""))


def tokens(config):
    # A single-token config ("token") still works; configure() rewrites it as "tokens".
    saved = config.get("tokens")
    return [t for t in (saved if isinstance(saved, list) else [config.get("token")]) if token_valid(t)]


def antigravity_config(config):
    cfg = config.get("antigravity")
    if not isinstance(cfg, dict) or not cfg.get("enabled"):
        return None
    model = cfg.get("model") or AGY_MODEL
    if not isinstance(model, (str, type(u""))) or not re.match(r"^[A-Za-z0-9_.-]+$", model):
        model = AGY_MODEL
    return {"enabled": True, "model": model}


def key(token):
    # Per-token state is keyed by a digest: tails can collide, tokens stay in config.json only.
    return hashlib.sha256(token.encode("ascii")).hexdigest()[:16]


def environment(token=None):
    # Do not inherit API keys, alternate providers, base URLs or proxy bypasses.
    env = {"HOME": ROOT, "PATH": "/usr/local/bin:/usr/bin:/bin", "LANG": "en_US.UTF-8"}
    for k in ("HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"):
        env[k] = PROXY
    env.update(NO_PROXY="", no_proxy="", CLAUDE_CONFIG_DIR=os.path.join(ROOT, ".claude"),
               DISABLE_AUTOUPDATER="1", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
    if token:
        env["CLAUDE_CODE_OAUTH_TOKEN"] = token
    return env


def command(args, env, data=b"", timeout=60, abort_on_err=None):
    # Files avoid pipe deadlocks and keep prompts/errors (potential credentials)
    # out of logs. Only fixed error categories are persisted.
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        process = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=out, stderr=err,
                                   env=env, cwd=ROOT, preexec_fn=os.setsid)
        try:
            process.stdin.write(data)
            process.stdin.close()
            deadline = time.time() + timeout
            while process.poll() is None and time.time() < deadline:
                if abort_on_err:
                    err.seek(0)
                    if abort_on_err in err.read(65536):
                        raise RuntimeError("auth_required")
                time.sleep(0.2)
            if process.poll() is None:
                raise RuntimeError("timeout")
            out.seek(0)
            err.seek(0)
            # stderr only goes back to the caller to tell error kinds apart; it is never stored.
            return (process.returncode, out.read(262144).decode("utf-8", "replace"),
                    err.read(65536).decode("utf-8", "replace"))
        finally:
            # Includes children left behind by the CLI.
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except OSError:
                pass
            process.wait()


def egress():
    code, output, _ = command(["curl", "--silent", "--show-error", "--fail", "--noproxy", "",
                            "--proxy", PROXY, "--connect-timeout", "8", "--max-time", "15",
                            "https://api.ipify.org"], environment(), timeout=20)
    ip = output.strip()
    if code or not re.match(r"^\d{1,3}(?:\.\d{1,3}){3}$", ip):
        raise RuntimeError("proxy_unavailable")
    return ip


def oauth_request(token, endpoint):
    headers = 'header = "Authorization: Bearer %s"\nheader = "anthropic-beta: oauth-2025-04-20"\n' % token
    code, output, _ = command(["curl", "--silent", "--show-error", "--noproxy", "",
                            "--proxy", PROXY, "--connect-timeout", "8", "--max-time", "20",
                            "--config", "-", "--write-out", "\n%{http_code}",
                            "https://api.anthropic.com/api/oauth/" + endpoint],
                           environment(), headers.encode("ascii"), timeout=25)
    if code:
        raise RuntimeError("usage_network_error")
    body, status = output.rsplit("\n", 1)
    return status, body


def usage(token):
    # setup-token may lack user:profile (403) and the endpoint rate-limits (429): both mean
    # "cannot inspect", NOT idle. wake() still sends; a message never moves an active window's reset.
    status, body = oauth_request(token, "usage")
    if status in ("403", "429"):
        return None
    if status != "200":
        raise RuntimeError("usage_http_" + status)
    return session_reset(json.loads(body))


def usage_snapshot(body):
    """Only return quota percentages/reset dates, never arbitrary API fields."""
    import math
    result = {"limits": []}
    source = body.get("limits") or [
        dict(kind=kind, percent=(body.get(key) or {}).get("utilization"),
             resets_at=(body.get(key) or {}).get("resets_at"))
        for key, kind in [("five_hour", "session"), ("seven_day", "weekly_all")]
    ]
    for item in source:
        kind, percent, reset = item.get("kind"), item.get("percent"), item.get("resets_at")
        if kind not in ("session", "weekly_all") or not isinstance(percent, (int, float)) or isinstance(percent, bool):
            continue
        if math.isnan(percent) or math.isinf(percent) or percent < 0:
            continue
        if reset is not None:
            iso_seconds(reset)
        result["limits"].append({"kind": kind, "percent": percent, "resets_at": reset})
    return result


def parse_profile(body):
    account, organization = body.get("account") or {}, body.get("organization") or {}
    email = account.get("email") or ""
    if not isinstance(email, type(u"")) or len(email) > 254 or not re.match(r"^[^\s@]+@[^\s@]+\.[^\s@]+$", email):
        email = ""
    plans = {"claude_max": "Max", "claude_pro": "Pro", "claude_team": "Team", "claude_enterprise": "Enterprise"}
    plan = plans.get(organization.get("organization_type"), "")
    tier = re.search(r"_(\d+x)$", organization.get("rate_limit_tier") or "")
    if plan == "Max" and tier:
        plan += " " + tier.group(1)
    # This is the same display field used by the official CLI when supplied.
    display = organization.get("plan_display_name")
    if isinstance(display, type(u"")) and 0 < len(display) <= 80 and not any(ord(c) < 32 for c in display):
        plan = display
    return {"result": "ok", "email": email, "plan": plan}


def profile():
    """Read identity on demand; never infer it from cached local accounts."""
    config = read_json("config.json")
    saved = tokens(config)
    if not saved:
        return {"result": "waiting_token", "accounts": []}
    try:
        if egress() != config.get("expected_egress_ip"):
            return {"result": "egress_mismatch", "accounts": []}
    except (RuntimeError, ValueError, IOError):
        return {"result": "unavailable", "accounts": []}
    return {"result": "ok", "accounts": [dict(account(t), tail=t[-4:]) for t in saved]}


def account(token):
    try:
        status_code, body = oauth_request(token, "profile")
        if status_code == "403":
            result = {"result": "no_profile_scope"}
        elif status_code == "401":
            return {"result": "expired"}
        elif status_code != "200":
            return {"result": "unavailable"}
        else:
            result = parse_profile(json.loads(body))
        try:
            usage_code, usage_body = oauth_request(token, "usage")
            result["usage_status"] = usage_code
            if usage_code == "200":
                result["usage"] = usage_snapshot(json.loads(usage_body))
        except (RuntimeError, ValueError, IOError, TypeError, AttributeError):
            result["usage_status"] = "unavailable"
        return result
    except (RuntimeError, ValueError, IOError, TypeError, AttributeError):
        return {"result": "unavailable"}


def cli_success(output):
    try:
        result = json.loads(output)
        return result.get("type") == "result" and result.get("is_error") is False and result.get("subtype") == "success"
    except (ValueError, AttributeError):
        return False


def agy_result(output):
    try:
        result = json.loads(output)
        if not isinstance(result, dict):
            return False, "", ""
        ok = result.get("status") == "SUCCESS"
        return ok, result.get("conversation_id") or "", result.get("error") or ""
    except (ValueError, AttributeError):
        return False, "", ""


def cleanup_agy_conversation(conv_id):
    if not isinstance(conv_id, (str, type(u""))) or not re.match(r"^[0-9a-fA-F-]+$", conv_id):
        return
    base = os.path.join(ROOT, ".gemini", "antigravity-cli")
    brain = os.path.join(base, "brain", conv_id)
    conv = os.path.join(base, "conversations", conv_id + ".pb")
    try:
        if os.path.isdir(brain):
            shutil.rmtree(brain)
    except OSError:
        pass
    try:
        if os.path.isfile(conv):
            os.unlink(conv)
    except OSError:
        pass


def states():
    return read_json("state.json").get("tokens") or {}


def agy_state():
    return read_json("state.json").get("antigravity") or {}


def record(result, now, token, **fields):
    state = {"result": result, "at": int(now)}
    state.update(fields)
    doc = read_json("state.json")
    saved = doc.get("tokens") or {}
    saved[key(token)] = state
    doc["tokens"] = saved
    write_json("state.json", doc)
    return result


def record_antigravity(result, now, **fields):
    state = {"result": result, "at": int(now)}
    state.update(fields)
    doc = read_json("state.json")
    doc["antigravity"] = state
    write_json("state.json", doc)
    return result


def failure(error):
    reason = str(error)
    if reason not in ("timeout", "proxy_unavailable", "usage_network_error",
                      "usage_http_401", "usage_http_500", "usage_http_503",
                      "auth_required", "agy_missing"):
        reason = "request_failed"
    return reason


def wake(now=None):
    now = time.time() if now is None else now
    config = read_json("config.json")
    if not config.get("enabled", True):
        return "paused"
    saved = tokens(config)
    agy = antigravity_config(config)
    if not saved and not agy:
        return "waiting_token"
    start = slot(now)
    if start is None:
        return "outside_window"
    previous = states()
    pending = [t for t in saved if not (previous.get(key(t), {}).get("at", 0) >= start
                                        and previous[key(t)].get("result") in ("sent", "active_window"))]
    prev_agy = agy_state()
    agy_pending = bool(agy) and not (prev_agy.get("at", 0) >= start
                                     and prev_agy.get("result") in ("sent", "active_window"))
    if not pending and not agy_pending:
        return "already_done"
    try:
        actual_ip = egress()
        if actual_ip != config.get("expected_egress_ip"):
            results = [record("egress_mismatch", now, t) for t in pending]
            if agy_pending:
                results.append(record_antigravity("egress_mismatch", now))
            return ",".join(results)
    except (RuntimeError, ValueError, IOError) as error:
        reason = failure(error)
        results = [record(reason, now, t) for t in pending]
        if agy_pending:
            results.append(record_antigravity(reason, now))
        return ",".join(results)
    # One account after another; the cron minutes behind wait on wake.lock.
    results = [wake_one(t, now, actual_ip) for t in pending]
    if agy_pending:
        results.append(wake_agy(agy["model"], now, actual_ip))
    return ",".join(results)


def wake_one(token, now, actual_ip):
    try:
        reset = usage(token)
        if reset is not None and reset > now:
            return record("active_window", now, token, resets_at=reset)
        code, output, _ = command([CLI, "-p", "--model", "haiku", "--effort", "low",
                                "--safe-mode", "--no-session-persistence", "--tools", "",
                                "--system-prompt", "Reply ok.", "--max-turns", "1",
                                "--output-format", "json"], environment(token), b"hi", 60)
        if code or not cli_success(output):
            return record("request_failed", now, token)
        # Successful model request is not proof of the expected reset.
        confirmed = None
        try:
            confirmed = usage(token)
        except (RuntimeError, ValueError):
            pass
        return record("sent", now, token, resets_at=confirmed, egress_ip=actual_ip)
    except (RuntimeError, ValueError, IOError) as error:
        return record(failure(error), now, token)


def agy_once(model):
    # One request; only the result code comes back, the conversation is deleted on success.
    code, output, err = command([AGY, "--model", model, "--output-format", "json",
                                 "--disable-slash-commands", "--print-timeout", "50s",
                                 "-p", "Reply ok."],
                                environment(), b"", 60, abort_on_err=b"Authentication required")
    ok, conv_id, err_msg = agy_result(output)
    if code == 0 and ok:
        cleanup_agy_conversation(conv_id)
        return "sent"
    if "authentication" in err_msg.lower():
        return "auth_required"
    if "invalid model" in (err_msg + err).lower():
        return "invalid_model"
    return "request_failed"


def listed_models():
    # `agy models` prints "<id>\t<Display Name>" per line on stdout (its progress line goes to stderr).
    # Now and then it gives up with "timed out waiting for available models", or hangs past the timeout: one more try.
    for _ in range(2):
        try:
            code, output, _ = command([AGY, "models"], environment(), b"", 60)
        except RuntimeError:
            continue
        if not code:
            return output
    return ""


def available_model(retired):
    for line in listed_models().splitlines():
        model = line.split("\t", 1)[0].strip()
        if model != retired and re.match(r"^gemini-[A-Za-z0-9_.-]+-low$", model):
            return model
    return None


def save_model(model):
    config = read_json("config.json")
    agy = config.get("antigravity")
    config["antigravity"] = dict(agy if isinstance(agy, dict) else {}, model=model)
    write_json("config.json", config)


def wake_agy(model, now, actual_ip):
    if not os.path.isfile(AGY):
        return record_antigravity("agy_missing", now)
    try:
        result = agy_once(model)
        if result == "invalid_model":
            # The server retired the model: move to the first available low-effort Gemini and keep it,
            # so the next run does not start from the retired one again.
            fallback = available_model(model)
            if fallback and agy_once(fallback) == "sent":
                save_model(fallback)
                result = "sent"
        if result == "sent":
            return record_antigravity("sent", now, egress_ip=actual_ip)
        return record_antigravity(result, now)
    except (RuntimeError, ValueError, IOError) as error:
        return record_antigravity(failure(error), now)


def status(now=None):
    now = time.time() if now is None else now
    config = read_json("config.json")
    previous = states()
    agy = antigravity_config(config)
    # Last 4 characters only identify which token is stored; cron tells the tile the schedule exists.
    entries = [{"tail": t[-4:], "state": previous.get(key(t), {})} for t in tokens(config)]
    first = entries[0] if entries else {"tail": "", "state": {}}
    # token_tail / state describe the first token for tiles that predate "tokens".
    return {"configured": bool(entries) or bool(agy), "enabled": bool(config.get("enabled", True)),
            "tokens": entries, "token_tail": first["tail"], "state": first["state"],
            "antigravity": {"enabled": bool(agy), "installed": os.path.isfile(AGY),
                            "model": agy["model"] if agy else AGY_MODEL, "state": agy_state()},
            "cron": os.path.isfile(CRON), "next_at": next_at(now),
            "schedule": "08:00,13:01,18:02,23:03 Asia/Shanghai",
            "expected_reset": "13:00,18:00,23:00,04:00 (not guaranteed)"}


def configure():
    while True:
        current = status()
        agy_info = current.get("antigravity") or {}
        print("\nClaudeTile VPS Waker | 08:00 13:01 18:02 23:03 Beijing (UTC+8)")
        print("Claude: %s | Antigravity: %s | Schedule: %s" % (
            ", ".join("..." + t["tail"] for t in current["tokens"]) or "MISSING",
            "enabled" if agy_info.get("enabled") else "disabled",
            "enabled" if current["enabled"] else "paused"))
        print("1. Add Claude OAuth token (hidden input)\n2. Pause\n3. Resume\n4. Remove a Claude token\n5. Login & enable Antigravity\n6. Toggle Antigravity on/off\n0. Exit")
        try:
            choice = input_line("Choose: ").strip()
        except (EOFError, KeyboardInterrupt):
            return
        config = read_json("config.json")
        saved = tokens(config)
        if choice == "0":
            return
        if choice == "1":
            token = getpass.getpass("Paste the token from claude setup-token: ").strip()
            if not token_valid(token):
                print("Invalid OAuth token format; no change saved.")
                continue
            if token in saved and config.get("enabled", True):
                print("This token (...%s) is already saved and enabled; nothing changed." % token[-4:])
                continue
            if token not in saved:
                saved.append(token)
            config["enabled"] = True
        elif choice in ("2", "3"):
            config["enabled"] = choice == "3"
        elif choice == "4" and saved:
            for i, t in enumerate(saved):
                print("%d. ...%s" % (i + 1, t[-4:]))
            try:
                index = int(input_line("Number to remove: ").strip()) - 1
            except (ValueError, EOFError, KeyboardInterrupt):
                continue
            if not 0 <= index < len(saved):
                continue
            saved.pop(index)
        elif choice == "5":
            if not os.path.isfile(AGY):
                print("Antigravity CLI (%s) is not installed on this VPS." % AGY)
                continue
            print("Starting Antigravity OAuth login via ISP proxy...")
            rc = subprocess.call([AGY, "--model", AGY_MODEL, "--disable-slash-commands", "-p", "Reply ok."],
                                 env=environment(), cwd=ROOT)
            if rc != 0:
                print("Antigravity login did not finish cleanly (exit %d)." % rc)
                continue
            config["antigravity"] = {"enabled": True, "model": AGY_MODEL}
            config["enabled"] = True
        elif choice == "6":
            cur = antigravity_config(config)
            if cur:
                config["antigravity"] = {"enabled": False, "model": cur["model"]}
            else:
                config["antigravity"] = {"enabled": True, "model": AGY_MODEL}
        else:
            continue
        config.pop("token", None)
        config["tokens"] = saved
        write_json("config.json", config)
        print("Saved. Next scheduled run is at %s Beijing."
              % time.strftime("%H:%M", time.gmtime(next_at(time.time()) + OFFSET)))


try:
    input_line = raw_input
except NameError:
    input_line = input


def main():
    action = sys.argv[1] if len(sys.argv) > 1 else "status"
    if action == "ssh":
        action = os.environ.get("SSH_ORIGINAL_COMMAND", "")
        if action not in ("status", "configure", "profile"):
            raise SystemExit("Only status, configure and profile are allowed.")
    if action == "status":
        print(json.dumps(status()))
    elif action == "configure":
        configure()
    elif action == "profile":
        print(json.dumps(profile()))
    elif action == "wake":
        import fcntl
        with open(os.path.join(ROOT, "wake.lock"), "a") as lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except IOError:
                return
            print(wake())
    else:
        raise SystemExit("Usage: waker.py status|configure|profile|wake")


if __name__ == "__main__":
    main()
