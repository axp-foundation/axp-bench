#!/usr/bin/env python3
"""Live OSWorld 2.1 benchmark runner comparing visual-cu vs axp-cu on Gemini."""

from __future__ import annotations

import argparse
import base64
import glob
import json
import os
import socket
import subprocess
import sys
import time
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

import requests

OSWORLD_ROOT = Path("/data/Projects/axp-bench/vendor/OSWorld")
sys.path.insert(0, str(OSWORLD_ROOT))
os.environ.setdefault("DOCKER_HOST", "unix:///run/podman/podman.sock")

from desktop_env.desktop_env import DesktopEnv  # noqa: E402
from desktop_env.providers.docker.provider import DockerProvider  # noqa: E402

_orig_create_container = DockerProvider._create_container


def _podman_create_container(self, **kwargs):
    # Use QEMU user-mode networking with explicit OSWorld service port forwarding
    # so Podman containers do not require legacy iptables NAT inside the container.
    kwargs.pop("cap_add", None)
    env = dict(kwargs.get("environment") or {})
    env["NETWORK"] = "user"
    env["USER_PORTS"] = "5000,9222,8080"
    kwargs["environment"] = env
    return _orig_create_container(self, **kwargs)


DockerProvider._create_container = _podman_create_container


DOMAINS = ["os", "libreoffice_calc", "libreoffice_writer", "chrome", "vs_code"]


@dataclass
class TaskResult:
    mode: str
    domain: str
    task_id: str
    score: float
    wall_s: float
    steps: int
    prompt_tokens: int
    output_tokens: int
    wire_bytes: int


def find_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def discover_tasks(num_tasks: int, task_ids: list[str] | None) -> list[tuple[str, Path]]:
    if task_ids:
        out: list[tuple[str, Path]] = []
        for raw in task_ids:
            p = Path(raw)
            if not p.is_absolute():
                p = OSWORLD_ROOT / "evaluation_examples" / "examples" / raw
            out.append((p.parent.name, p))
        return out

    examples_dir = OSWORLD_ROOT / "evaluation_examples" / "examples"
    per_domain: dict[str, list[Path]] = {}
    for dom in DOMAINS:
        files = sorted(Path(p) for p in glob.glob(str(examples_dir / dom / "*.json")))
        if files:
            per_domain[dom] = files

    selected: list[tuple[str, Path]] = []
    idx = 0
    while len(selected) < num_tasks:
        added = False
        for dom in DOMAINS:
            files = per_domain.get(dom, [])
            if idx < len(files):
                selected.append((dom, files[idx]))
                added = True
                if len(selected) >= num_tasks:
                    break
        if not added:
            break
        idx += 1
    return selected


def call_gemini(
    model: str,
    api_key: str,
    prompt: str,
    png_bytes: bytes | None = None,
) -> tuple[dict[str, Any], int, int, int]:
    url = f"https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
    parts: list[dict[str, Any]] = [{"text": prompt}]
    if png_bytes is not None:
        parts.append(
            {
                "inline_data": {
                    "mime_type": "image/png",
                    "data": base64.b64encode(png_bytes).decode("ascii"),
                }
            }
        )

    payload = {
        "contents": [{"role": "user", "parts": parts}],
        "generationConfig": {
            "temperature": 0.1,
            "responseMimeType": "application/json",
        },
    }
    raw_req = json.dumps(payload).encode("utf-8")
    resp = requests.post(
        url,
        headers={
            "Content-Type": "application/json",
            "x-goog-api-key": api_key,
        },
        data=raw_req,
        timeout=90,
    )
    resp.raise_for_status()
    raw_resp = resp.content
    data = resp.json()

    usage = data.get("usageMetadata", {})
    prompt_tok = int(usage.get("promptTokenCount", 0))
    out_tok = int(usage.get("candidatesTokenCount", 0))
    wire_bytes = len(raw_req) + len(raw_resp)

    text = ""
    candidates = data.get("candidates", [])
    if candidates:
        for part in candidates[0].get("content", {}).get("parts", []):
            if part.get("thought"):
                continue
            if "text" in part:
                text = part["text"]
                break

    try:
        parsed = json.loads(text)
    except json.JSONDecodeError:
        parsed = {"action": "wait"}
    return parsed, prompt_tok, out_tok, wire_bytes


def action_to_pyautogui(act: dict[str, Any]) -> str:
    kind = str(act.get("action", "wait")).lower()
    if kind == "done":
        return "DONE"
    if kind == "wait":
        return "WAIT"
    if kind == "click":
        x, y = int(act.get("x", 0)), int(act.get("y", 0))
        return f"pyautogui.click({x}, {y})"
    if kind == "double_click":
        x, y = int(act.get("x", 0)), int(act.get("y", 0))
        return f"pyautogui.doubleClick({x}, {y})"
    if kind == "type":
        txt = json.dumps(str(act.get("text", "")))
        return f"pyautogui.write({txt}, interval=0.02)"
    if kind == "hotkey":
        keys = [json.dumps(str(k)) for k in act.get("keys", [])]
        return f"pyautogui.hotkey({', '.join(keys)})"
    if kind == "scroll":
        x, y = int(act.get("x", 960)), int(act.get("y", 540))
        clicks = int(act.get("clicks", -3))
        return f"pyautogui.scroll({clicks}, x={x}, y={y})"
    return "WAIT"


def run_visual_cu(
    env: DesktopEnv,
    task_cfg: dict[str, Any],
    domain: str,
    model: str,
    api_key: str,
    max_steps: int,
) -> TaskResult:
    t0 = time.monotonic()
    obs = env.reset(task_config=task_cfg)
    instruction = task_cfg.get("instruction", "")
    prompt_toks = 0
    out_toks = 0
    wire_bytes = 0
    steps = 0

    for step in range(1, max_steps + 1):
        steps = step
        png = obs.get("screenshot") if isinstance(obs, dict) else None
        prompt = (
            f"You are controlling an Ubuntu 1920x1080 desktop.\n"
            f"Task: {instruction}\n"
            f"Step {step}/{max_steps}.\n"
            f'Return JSON: {{"action": "click"|"double_click"|"type"|"hotkey"|"scroll"|"wait"|"done", '
            f'"x": int, "y": int, "text": str, "keys": [str], "clicks": int}}'
        )
        act, pt, ot, wb = call_gemini(model, api_key, prompt, png_bytes=png)
        prompt_toks += pt
        out_toks += ot
        wire_bytes += wb

        code = action_to_pyautogui(act)
        obs, _reward, done, _info = env.step(code, pause=1.0)
        if done or code == "DONE":
            break

    score = float(env.evaluate())
    return TaskResult(
        mode="visual-cu",
        domain=domain,
        task_id=str(task_cfg.get("id", "unknown")),
        score=score,
        wall_s=time.monotonic() - t0,
        steps=steps,
        prompt_tokens=prompt_toks,
        output_tokens=out_toks,
        wire_bytes=wire_bytes,
    )


def wait_for_port(host: str, port: int, timeout_s: float = 10.0) -> None:
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        try:
            with socket.create_connection((host, port), timeout=0.5):
                return
        except OSError:
            time.sleep(0.1)
    raise TimeoutError(f"axp-cu-server did not listen on {host}:{port}")


def run_axp_cu(
    env: DesktopEnv,
    task_cfg: dict[str, Any],
    domain: str,
    model: str,
    api_key: str,
    max_steps: int,
    axp_bin: str,
) -> TaskResult:
    t0 = time.monotonic()
    env.reset(task_config=task_cfg)
    instruction = task_cfg.get("instruction", "")

    vm_port = getattr(env.provider, "server_port", 5000)
    axp_port = find_free_port()
    axp_base = f"http://127.0.0.1:{axp_port}"

    proc = subprocess.Popen(
        [
            axp_bin,
            "--vm-url",
            f"http://127.0.0.1:{vm_port}",
            "--listen",
            f"127.0.0.1:{axp_port}",
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )

    prompt_toks = 0
    out_toks = 0
    wire_bytes = 0
    steps = 0

    try:
        wait_for_port("127.0.0.1", axp_port, timeout_s=10.0)

        rpc_id = 0

        def axp_rpc(method: str, params: dict[str, Any], timeout: int = 20) -> Any:
            nonlocal rpc_id
            rpc_id += 1
            r = requests.post(
                f"{axp_base}/",
                json={"jsonrpc": "2.0", "id": rpc_id, "method": method, "params": params},
                timeout=timeout,
            )
            r.raise_for_status()
            body = r.json()
            if "error" in body and body["error"] is not None:
                raise RuntimeError(f"AXP RPC {method} error: {body['error']}")
            return body.get("result")

        sess = axp_rpc(
            "session.open",
            {
                "sandbox_tier": "dev-none",
                "capabilities": [
                    "tool:ui_click",
                    "tool:ui_type",
                    "tool:ui_hotkey",
                    "tool:ui_scroll",
                    "tool:shell_exec",
                    "tool:screen_capture",
                ],
                "workspace": "/tmp",
            },
        )
        session_id = sess["session_id"]
        cap_token = sess["cap_token"]

        idx_json = axp_rpc(
            "axp.index",
            {"session_id": session_id, "cap_token": cap_token},
        )

        def capture_via_axp() -> bytes | None:
            try:
                jr = axp_rpc(
                    "job.start",
                    {
                        "session_id": session_id,
                        "cap_token": cap_token,
                        "kind": "capability",
                        "name": "screen_capture",
                        "params": {},
                        "wait_ms": 15000,
                    },
                    timeout=20,
                )
                ro = jr.get("result") if isinstance(jr, dict) else None
                if isinstance(ro, dict) and "base64" in ro:
                    return base64.b64decode(ro["base64"])
            except Exception:
                pass
            return None

        history: list[str] = []
        # Hybrid CU: capture initial desktop frame via AXP on step 1 so the agent
        # sees open GUI apps immediately, then skip screenshots during pure shell_exec steps.
        pending_png: bytes | None = capture_via_axp()
        for step in range(1, max_steps + 1):
            steps = step
            try:
                a11y = axp_rpc(
                    "state.read",
                    {"session_id": session_id, "cap_token": cap_token, "uri": "desktop://a11y"},
                    timeout=15,
                )
            except Exception as e:
                a11y = {"error": str(e)}

            hist_text = "\n".join(history[-8:]) if history else "(none yet)"
            prompt = (
                f"You are a hybrid Ubuntu 22.04 desktop agent controlling a live VM via AXP.\n"
                f"Task: {instruction}\n"
                f"Step {step}/{max_steps}.\n"
                f"Tools (compact axp.index): {json.dumps(idx_json)}\n"
                f"Tool signatures: ui_click(x, y, button?, double?), ui_type(text, press_enter?), "
                f"ui_hotkey(keys: [str]), ui_scroll(x, y, clicks), shell_exec(command), screen_capture().\n"
                f"Desktop a11y state: {json.dumps(a11y)}\n"
                f"Previous steps:\n{hist_text}\n"
                f'Return JSON: {{"tool": "ui_click"|"ui_type"|"ui_hotkey"|"ui_scroll"|"shell_exec"|"screen_capture"|"done", "args": {{...}}}}.\n'
                f"Strategy: use shell_exec (bash/python3/gsettings/dconf/openpyxl/etc.) when it solves or verifies the task directly; "
                f"if an app like LibreOffice already has a file open and you modify it on disk, save/close or use GUI (ui_click/ui_hotkey) so the saved file reflects your changes. "
                f"Verify the final state before returning tool=\"done\"."
            )
            act, pt, ot, wb = call_gemini(model, api_key, prompt, png_bytes=pending_png)
            pending_png = None
            prompt_toks += pt
            out_toks += ot
            wire_bytes += wb

            tool = str(act.get("tool", "done"))
            if tool == "done":
                print(f"  [axp-cu step {step}] done", flush=True)
                break
            args = act.get("args", {})
            try:
                job_res = axp_rpc(
                    "job.start",
                    {
                        "session_id": session_id,
                        "cap_token": cap_token,
                        "kind": "capability",
                        "name": tool,
                        "params": args,
                        "wait_ms": 15000,
                    },
                    timeout=25,
                )
                result_obj = job_res.get("result") if isinstance(job_res, dict) else job_res
                if tool == "screen_capture" and isinstance(result_obj, dict) and "base64" in result_obj:
                    pending_png = base64.b64decode(result_obj["base64"])
                    obs_summary = f"screenshot captured ({len(pending_png)} bytes)"
                else:
                    obs_summary = json.dumps(result_obj)[:1000]
            except Exception as e:
                obs_summary = f"error: {e}"
            print(f"  [axp-cu step {step}] {tool}({json.dumps(args)[:120]}) -> {obs_summary[:140]}", flush=True)
            history.append(f"step {step}: {tool}({json.dumps(args)[:200]}) -> {obs_summary}")
            # Re-capture visual frame after GUI actions so the agent sees UI updates.
            if tool in ("ui_click", "ui_type", "ui_hotkey", "ui_scroll"):
                time.sleep(0.5)
                pending_png = capture_via_axp()
            else:
                time.sleep(0.15)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()

    score = float(env.evaluate())
    return TaskResult(
        mode="axp-cu",
        domain=domain,
        task_id=str(task_cfg.get("id", "unknown")),
        score=score,
        wall_s=time.monotonic() - t0,
        steps=steps,
        prompt_tokens=prompt_toks,
        output_tokens=out_toks,
        wire_bytes=wire_bytes,
    )


def print_summary(results: list[TaskResult]) -> None:
    print(
        "\nMode | Avg Score | Pass (>=1.0) | Mean(s) | Steps/task | Tok/task | Bytes/task | vs Old CU (660s) | vs Skydive (120s)"
    )
    print("-" * 118)
    for mode in ["visual-cu", "axp-cu"]:
        rows = [r for r in results if r.mode == mode]
        if not rows:
            continue
        n = len(rows)
        avg_score = sum(r.score for r in rows) / n
        passed = sum(1 for r in rows if r.score >= 1.0)
        mean_s = sum(r.wall_s for r in rows) / n
        steps = sum(r.steps for r in rows) / n
        toks = sum(r.prompt_tokens + r.output_tokens for r in rows) / n
        wbytes = sum(r.wire_bytes for r in rows) / n
        vs_old = 660.0 / max(mean_s, 0.01)
        vs_sky = 120.0 / max(mean_s, 0.01)
        print(
            f"{mode:<9} | {avg_score:>9.3f} | {passed:>5}/{n:<6} | {mean_s:>7.2f} | "
            f"{steps:>10.1f} | {toks:>8.0f} | {wbytes:>10.0f} | {vs_old:>14.2f}x | {vs_sky:>15.2f}x"
        )


def main() -> int:
    parser = argparse.ArgumentParser(description="Real OSWorld 2.1 benchmark runner")
    parser.add_argument("--mode", choices=["visual-cu", "axp-cu", "all"], default="all")
    parser.add_argument("--model", default="gemini-4-hydrogen")
    parser.add_argument("--tasks", type=int, default=5)
    parser.add_argument("--task-ids", nargs="*", default=None)
    parser.add_argument("--max-steps", type=int, default=15)
    parser.add_argument("--axp-bin", default="/data/Projects/axp-cu/target/release/axp-cu-server")
    parser.add_argument("--output", default=None)
    args = parser.parse_args()

    api_key = os.environ.get("GEMINI_API_KEY") or os.environ.get("GOOGLE_API_KEY") or ""
    if not api_key:
        print("Error: GEMINI_API_KEY or GOOGLE_API_KEY must be set", file=sys.stderr)
        return 1

    tasks = discover_tasks(args.tasks, args.task_ids)
    if not tasks:
        print("Error: no OSWorld tasks found", file=sys.stderr)
        return 1

    env = DesktopEnv(
        provider_name="docker",
        os_type="Ubuntu",
        action_space="pyautogui",
        require_a11y_tree=True,
        headless=True,
    )

    results: list[TaskResult] = []
    modes = ["visual-cu", "axp-cu"] if args.mode == "all" else [args.mode]

    try:
        for domain, task_path in tasks:
            with open(task_path, encoding="utf-8") as f:
                task_cfg = json.load(f)
            for mode in modes:
                if mode == "visual-cu":
                    res = run_visual_cu(env, task_cfg, domain, args.model, api_key, args.max_steps)
                else:
                    res = run_axp_cu(
                        env, task_cfg, domain, args.model, api_key, args.max_steps, args.axp_bin
                    )
                results.append(res)
                print(
                    f"[{res.mode}] {res.domain}/{res.task_id}: score={res.score:.2f} "
                    f"wall={res.wall_s:.2f}s steps={res.steps} "
                    f"tok={res.prompt_tokens + res.output_tokens} bytes={res.wire_bytes}"
                )
    finally:
        env.close()

    print_summary(results)

    if args.output:
        with open(args.output, "w", encoding="utf-8") as f:
            json.dump([asdict(r) for r in results], f, indent=2)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
