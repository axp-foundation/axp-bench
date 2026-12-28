#!/usr/bin/env python3
"""Live OSWorld 2.1 benchmark runner comparing visual-cu vs axp-cu on Gemini."""

from __future__ import annotations

import argparse
import base64
import glob
import json
import math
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
ALL_10_DOMAINS = [
    "os",
    "libreoffice_calc",
    "libreoffice_writer",
    "libreoffice_impress",
    "chrome",
    "vs_code",
    "vlc",
    "gimp",
    "thunderbird",
    "multi_apps",
]


@dataclass
class TaskResult:
    mode: str
    domain: str
    task_id: str
    score: float
    agent_s: float
    wall_s: float
    steps: int
    prompt_tokens: int
    output_tokens: int
    wire_bytes: int
    reset_ms: float
    obs_ms: float
    llm_ms: float
    exec_ms: float
    eval_ms: float
    other_ms: float
    screen_304_hits: int = 0
    axp_wire_bytes: int = 0
    model_payload_bytes: int = 0
    a11y_unchanged_hits: int = 0
    screen_skipped_model_uploads: int = 0
    cached_tokens: int = 0
    thoughts_tokens: int = 0
    tokens: int = 0
    repeat: int = 1
    error: str = ""


def failed_result(mode: str, domain: str, task_id: str, repeat: int, error: str) -> TaskResult:
    """A run that crashed. It counts as not passed and has no meaningful times."""
    return TaskResult(
        mode=mode,
        domain=domain,
        task_id=task_id,
        score=0.0,
        agent_s=0.0,
        wall_s=0.0,
        steps=0,
        prompt_tokens=0,
        output_tokens=0,
        wire_bytes=0,
        reset_ms=0.0,
        obs_ms=0.0,
        llm_ms=0.0,
        exec_ms=0.0,
        eval_ms=0.0,
        other_ms=0.0,
        repeat=repeat,
        error=error or "unknown error",
    )


def find_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def discover_tasks(
    num_tasks: int,
    task_ids: list[str] | None,
    task_id_filters: list[str] | None = None,
    nogdrive: bool = False,
) -> list[tuple[str, Path]]:
    examples_dir = OSWORLD_ROOT / "evaluation_examples" / "examples"

    if task_id_filters:
        out: list[tuple[str, Path]] = []
        seen: set[Path] = set()
        for raw in task_id_filters:
            if "/" in raw:
                dom, id_part = raw.split("/", 1)
                search_domains = [dom]
            else:
                id_part = raw
                search_domains = DOMAINS
            if id_part.endswith(".json"):
                id_part = id_part[:-5]

            matched: list[tuple[str, Path]] = []
            for dom in search_domains:
                for p in sorted(Path(f) for f in glob.glob(str(examples_dir / dom / "*.json"))):
                    if p.stem == id_part or p.stem.startswith(id_part):
                        matched.append((dom, p))

            if not matched:
                raise ValueError(f"Task filter {raw!r} matched 0 tasks")

            for dom, p in matched:
                if p not in seen:
                    seen.add(p)
                    out.append((dom, p))
        return out

    if task_ids:
        out = []
        for raw in task_ids:
            p = Path(raw)
            if not p.is_absolute():
                p = examples_dir / raw
            out.append((p.parent.name, p))
        return out
    active_domains = ALL_10_DOMAINS if nogdrive else DOMAINS
    per_domain: dict[str, list[Path]] = {}
    if nogdrive:
        nogdrive_path = OSWORLD_ROOT / "evaluation_examples" / "test_nogdrive.json"
        with open(nogdrive_path, encoding="utf-8") as f:
            nogdrive_map = json.load(f)
        for dom in active_domains:
            ids = nogdrive_map.get(dom, [])
            files = [examples_dir / dom / f"{tid}.json" for tid in ids if (examples_dir / dom / f"{tid}.json").exists()]
            if files:
                per_domain[dom] = files
    else:
        for dom in active_domains:
            files = sorted(Path(p) for p in glob.glob(str(examples_dir / dom / "*.json")))
            if files:
                per_domain[dom] = files

    selected: list[tuple[str, Path]] = []
    idx = 0
    while len(selected) < num_tasks:
        added = False
        for dom in active_domains:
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
    image_bytes: bytes | None = None,
    image_mime: str = "image/png",
    extra_images: list[tuple[bytes, str]] | None = None,
    thinking_budget: int | None = None,
    system_prompt: str | None = None,
) -> tuple[dict[str, Any], int, int, int, int, int, int]:
    url = f"https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
    parts: list[dict[str, Any]] = [{"text": prompt}]
    if image_bytes is not None:
        parts.append(
            {
                "inline_data": {
                    "mime_type": image_mime,
                    "data": base64.b64encode(image_bytes).decode("ascii"),
                }
            }
        )
    if extra_images:
        for extra_bytes, extra_mime in extra_images:
            parts.append(
                {
                    "inline_data": {
                        "mime_type": extra_mime,
                        "data": base64.b64encode(extra_bytes).decode("ascii"),
                    }
                }
            )

    gen_cfg: dict[str, Any] = {
        "temperature": 0.1,
        "responseMimeType": "application/json",
    }
    if thinking_budget is not None:
        gen_cfg["thinkingConfig"] = {"thinkingBudget": thinking_budget}
    payload: dict[str, Any] = {
        "contents": [{"role": "user", "parts": parts}],
        "generationConfig": gen_cfg,
    }
    if system_prompt:
        payload["systemInstruction"] = {"parts": [{"text": system_prompt}]}
    raw_req = json.dumps(payload).encode("utf-8")
    resp: requests.Response | None = None
    for attempt in range(1, 4):
        try:
            resp = requests.post(
                url,
                headers={
                    "Content-Type": "application/json",
                    "x-goog-api-key": api_key,
                },
                data=raw_req,
                timeout=90,
            )
            if resp.status_code in (429, 500, 502, 503, 504):
                if attempt < 3:
                    print(
                        f"  [call_gemini] transient error (HTTP {resp.status_code}), retrying attempt {attempt}/3",
                        flush=True,
                    )
                    time.sleep(2 * attempt)
                    continue
                resp.raise_for_status()
            resp.raise_for_status()
            break
        except (requests.exceptions.Timeout, requests.exceptions.ConnectionError) as exc:
            if attempt < 3:
                print(
                    f"  [call_gemini] transient error ({exc}), retrying attempt {attempt}/3",
                    flush=True,
                )
                time.sleep(2 * attempt)
                continue
            raise
    assert resp is not None
    data = resp.json()

    usage = data.get("usageMetadata", {})
    prompt_tok = int(usage.get("promptTokenCount", 0))
    cached_tok = int(usage.get("cachedContentTokenCount", 0))
    out_tok = int(usage.get("candidatesTokenCount", 0))
    thoughts_tok = int(usage.get("thoughtsTokenCount", 0))
    total_tok = int(usage.get("totalTokenCount", 0))
    model_payload_bytes = len(raw_req)

    text = ""
    candidates = data.get("candidates", [])
    if candidates:
        for part in candidates[0].get("content", {}).get("parts", []):
            if part.get("thought"):
                continue
            if "text" in part:
                text = part["text"]
                break

    if not text.strip():
        print("  [call_gemini] empty response text", flush=True)
        return {}, prompt_tok, cached_tok, out_tok, thoughts_tok, total_tok, model_payload_bytes

    try:
        parsed = json.loads(text)
        if not isinstance(parsed, dict):
            parsed = {}
    except json.JSONDecodeError:
        parsed = {}
    return parsed, prompt_tok, cached_tok, out_tok, thoughts_tok, total_tok, model_payload_bytes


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


# Every mode waits this long for the screen to settle after an input action.
INPUT_SETTLE_S = 0.5
HISTORY_STEPS = 8


def recent_steps(history: list[str]) -> str:
    """The previous steps as every mode shows them to the model."""
    return "\n".join(history[-HISTORY_STEPS:]) or "(none yet)"


def reset_env(env: DesktopEnv, task_cfg: dict[str, Any]) -> Any:
    """Start a task on a fresh VM, whatever ran before.

    The environment only restores its snapshot when it knows that it was used, and it does
    not see actions that go through AXP instead of `env.step`.
    """
    env.is_environment_used = True
    return env.reset(task_config=task_cfg)


def run_visual_cu(
    env: DesktopEnv,
    task_cfg: dict[str, Any],
    domain: str,
    model: str,
    api_key: str,
    max_steps: int,
    repeat: int = 1,
) -> TaskResult:
    t0 = time.monotonic()
    reset_t0 = time.monotonic()
    obs = reset_env(env, task_cfg)
    reset_ms = (time.monotonic() - reset_t0) * 1000.0
    instruction = task_cfg.get("instruction", "")
    prompt_toks = 0
    cached_toks = 0
    out_toks = 0
    thoughts_toks = 0
    total_toks = 0
    axp_wire_bytes = 0
    model_payload_bytes = 0
    steps = 0
    obs_ms = 0.0
    llm_ms = 0.0
    exec_ms = 0.0
    history: list[str] = []

    for step in range(1, max_steps + 1):
        steps = step
        obs_t0 = time.monotonic()
        png = obs.get("screenshot") if isinstance(obs, dict) else None
        if isinstance(png, (bytes, bytearray)):
            axp_wire_bytes += len(png)
        prompt = (
            f"You are controlling an Ubuntu 1920x1080 desktop.\n"
            f"Task: {instruction}\n"
            f"Step {step}/{max_steps}.\n"
            f"Previous steps:\n{recent_steps(history)}\n"
            f'Verify the final state before returning action="done".\n'
            f'Return JSON: {{"action": "click"|"double_click"|"type"|"hotkey"|"scroll"|"wait"|"done", '
            f'"x": int, "y": int, "text": str, "keys": [str], "clicks": int}}'
        )
        obs_ms += (time.monotonic() - obs_t0) * 1000.0

        llm_t0 = time.monotonic()
        act, pt, ct, ot, tht, tt, mpb = call_gemini(
            model, api_key, prompt, image_bytes=png, image_mime="image/png"
        )
        llm_ms += (time.monotonic() - llm_t0) * 1000.0
        prompt_toks += pt
        cached_toks += ct
        out_toks += ot
        thoughts_toks += tht
        total_toks += tt
        model_payload_bytes += mpb

        if not isinstance(act, dict) or (not act.get("action") and act.get("done") is not True):
            print(f"  [visual-cu step {step}] invalid JSON -> retrying", flush=True)
            history.append(
                f'step {step}: Invalid/empty JSON response. Return ONLY valid JSON: '
                '{"action": "click"|"double_click"|"type"|"hotkey"|"scroll"|"wait"|"done", '
                '"x": int, "y": int, "text": str, "keys": [str], "clicks": int}'
            )
            continue
        if act.get("done") is True and not act.get("action"):
            act = {"action": "done"}

        exec_t0 = time.monotonic()
        code = action_to_pyautogui(act)
        obs, _reward, done, _info = env.step(code, pause=INPUT_SETTLE_S)
        exec_ms += (time.monotonic() - exec_t0) * 1000.0
        history.append(f"step {step}: {json.dumps(act)[:200]}")
        if done or code == "DONE":
            break

    eval_t0 = time.monotonic()
    score = float(env.evaluate())
    eval_ms = (time.monotonic() - eval_t0) * 1000.0
    wall_s = time.monotonic() - t0
    wall_ms = wall_s * 1000.0
    other_ms = max(0.0, wall_ms - (reset_ms + obs_ms + llm_ms + exec_ms + eval_ms))
    agent_s = (obs_ms + llm_ms + exec_ms + other_ms) / 1000.0
    return TaskResult(
        mode="visual-cu",
        domain=domain,
        task_id=str(task_cfg.get("id", "unknown")),
        score=score,
        agent_s=round(agent_s, 4),
        wall_s=round(wall_s, 4),
        steps=steps,
        prompt_tokens=prompt_toks,
        output_tokens=out_toks,
        wire_bytes=axp_wire_bytes,
        reset_ms=round(reset_ms, 2),
        obs_ms=round(obs_ms, 2),
        llm_ms=round(llm_ms, 2),
        exec_ms=round(exec_ms, 2),
        eval_ms=round(eval_ms, 2),
        other_ms=round(other_ms, 2),
        axp_wire_bytes=axp_wire_bytes,
        model_payload_bytes=model_payload_bytes,
        cached_tokens=cached_toks,
        thoughts_tokens=thoughts_toks,
        tokens=total_toks,
        repeat=repeat,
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
    mode: str = "axp-cu-hybrid",
    repeat: int = 1,
    ocr_models_dir: str | None = None,
    ocr_tier: str = "tiny",
    use_scene: bool = True,
) -> TaskResult:
    if mode == "axp-cu":
        mode = "axp-cu-hybrid"
    t0 = time.monotonic()
    reset_t0 = time.monotonic()
    reset_env(env, task_cfg)
    reset_ms = (time.monotonic() - reset_t0) * 1000.0
    instruction = task_cfg.get("instruction", "")

    vm_port = getattr(env.provider, "server_port", 5000)
    chromium_port = getattr(env.provider, "chromium_port", None) or getattr(env, "chromium_port", 9222)
    axp_port = find_free_port()
    axp_base = f"http://127.0.0.1:{axp_port}"

    axp_cmd = [
        axp_bin,
        "--vm-url",
        f"http://127.0.0.1:{vm_port}",
        "--listen",
        f"127.0.0.1:{axp_port}",
    ]
    if mode == "axp-cu-visual-sota":
        axp_cmd.extend(["--backend", "osworld"])
    elif mode == "axp-cu-hybrid":
        axp_cmd.extend(["--plugin", "office", "--plugin", "browser"])
    if ocr_models_dir and os.path.isdir(ocr_models_dir):
        axp_cmd.extend(["--ocr-models-dir", ocr_models_dir, "--ocr-tier", ocr_tier])
    axp_env = os.environ.copy()
    axp_env["AXP_CU_CDP_URL"] = f"http://127.0.0.1:{chromium_port}"
    proc = subprocess.Popen(
        axp_cmd,
        env=axp_env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )

    prompt_toks = 0
    cached_toks = 0
    out_toks = 0
    thoughts_toks = 0
    total_toks = 0
    axp_wire_bytes = 0
    model_payload_bytes = 0
    steps = 0
    obs_ms = 0.0
    llm_ms = 0.0
    exec_ms = 0.0
    screen_304_hits = 0
    a11y_unchanged_hits = 0
    screen_skipped_model_uploads = 0
    last_screen_etag: str | None = None
    last_frame_seq: int | None = None
    last_image_width: int | None = None
    last_image_height: int | None = None

    ui_caps = [
        "tool:ui_click",
        "tool:ui_type",
        "tool:ui_hotkey",
        "tool:ui_scroll",
    ]
    if mode == "axp-cu-visual-sota":
        capabilities = [
            "tool:screen_crop",
            "tool:ui_click",
            "tool:ui_mouse_drag",
            "tool:ui_scroll",
            "tool:ui_type",
            "tool:ui_hotkey",
            "tool:ui_key_press",
        ]
    elif mode == "axp-cu-default":
        capabilities = ui_caps + [
            "tool:screen_crop",
            "tool:ui_key_press",
            "tool:shell_exec",
            "tool:resource_inspect_state",
            "tool:resource_coherent_exec",
            "tool:window_list",
            "tool:window_focus",
            "tool:clipboard_read",
            "tool:clipboard_write",
        ]
    elif mode == "axp-cu-hybrid":
        capabilities = ui_caps + [
            "tool:screen_crop",
            "tool:ui_key_press",
            "tool:shell_exec",
            "tool:resource_inspect_state",
            "tool:resource_coherent_exec",
            "tool:window_list",
            "tool:window_focus",
            "tool:clipboard_read",
            "tool:clipboard_write",
            "tool:office_inspect_sheet",
            "tool:office_edit_cells",
            "tool:office_inspect_doc",
            "tool:office_edit_doc",
            "tool:office_inspect_slides",
            "tool:office_edit_slides",
            "tool:browser_tabs",
            "tool:browser_navigate",
            "tool:browser_dom_snapshot",
            "tool:browser_click",
            "tool:browser_type",
            "tool:browser_eval",
            "tool:browser_screenshot",
            "tool:browser_wait",
        ]
    else:
        capabilities = ui_caps

    use_a11y = mode in ("axp-cu-structured", "axp-cu-default", "axp-cu-hybrid")
    always_jpeg = mode in ("axp-cu-streaming", "axp-cu-structured")

    try:
        wait_for_port("127.0.0.1", axp_port, timeout_s=10.0)

        rpc_id = 0

        def axp_rpc(method: str, params: dict[str, Any], timeout: int = 20) -> Any:
            nonlocal rpc_id, axp_wire_bytes
            rpc_id += 1
            r = requests.post(
                f"{axp_base}/",
                json={"jsonrpc": "2.0", "id": rpc_id, "method": method, "params": params},
                timeout=timeout,
            )
            axp_wire_bytes += len(r.content)
            r.raise_for_status()
            body = r.json()
            if "error" in body and body["error"] is not None:
                raise RuntimeError(f"AXP RPC {method} error: {body['error']}")
            return body.get("result")

        sess = axp_rpc(
            "session.open",
            {
                "sandbox_tier": "dev-none",
                "capabilities": capabilities,
                "workspace": "/tmp",
            },
        )
        session_id = sess["session_id"]
        cap_token = sess["cap_token"]

        idx_json = axp_rpc(
            "axp.index",
            {"session_id": session_id, "cap_token": cap_token},
        )

        def capture_jpeg() -> tuple[bytes | None, bool]:
            nonlocal screen_304_hits, last_screen_etag, last_frame_seq, last_image_width, last_image_height, axp_wire_bytes
            try:
                headers = {"If-None-Match": last_screen_etag} if last_screen_etag else {}
                r = requests.get(
                    f"{axp_base}/media/screen.jpg",
                    params={"q": 75, "max_w": 1280},
                    headers=headers,
                    timeout=15,
                )
                axp_wire_bytes += len(r.content)
                frame_seq_hdr = r.headers.get("X-Frame-Seq")
                img_w_hdr = r.headers.get("X-Image-Width")
                img_h_hdr = r.headers.get("X-Image-Height")
                if img_w_hdr and img_w_hdr.isdigit():
                    last_image_width = int(img_w_hdr)
                if img_h_hdr and img_h_hdr.isdigit():
                    last_image_height = int(img_h_hdr)
                if r.status_code == 304:
                    screen_304_hits += 1
                    etag = r.headers.get("ETag")
                    if etag:
                        last_screen_etag = etag
                    if frame_seq_hdr and frame_seq_hdr.isdigit():
                        last_frame_seq = int(frame_seq_hdr)
                    return None, True
                r.raise_for_status()
                etag = r.headers.get("ETag")
                if etag:
                    last_screen_etag = etag
                if frame_seq_hdr and frame_seq_hdr.isdigit():
                    last_frame_seq = int(frame_seq_hdr)
                return r.content, False
            except Exception:
                return None, False

        def _compact_a11y(obj: Any, limit: int = 3500) -> str:
            text = json.dumps(obj, separators=(",", ":"))
            if len(text) > limit:
                return text[:limit] + "...[truncated]"
            return text

        if mode == "axp-cu-visual-sota":
            tool_sigs = (
                'screen_crop(x, y, w, h, coord_space="image", grid=true), '
                'ui_click(x, y, button?, double?, hover_ms?, coord_space="image", frame_seq?, stale_mode="structural", verify_visual=true, echo_crop=false), '
                'ui_mouse_drag(from_x, from_y, to_x, to_y, button?, duration_ms?, steps?, coord_space="image", verify_visual=true), '
                'ui_scroll(x, y, clicks, coord_space="image", frame_seq?, stale_mode="structural", verify_visual=true), '
                'ui_type(text, press_enter?, mode="auto", verify_visual=true), '
                'ui_hotkey(keys: [str], verify_visual=true), '
                'ui_key_press(key, hold_ms?, verify_visual=true)'
            )
            tool_enum = (
                '"screen_crop"|"ui_click"|"ui_mouse_drag"|"ui_scroll"|'
                '"ui_type"|"ui_hotkey"|"ui_key_press"|"done"'
            )
            strategy = (
                "Pure-visual mode: all coordinates use coord_space=\"image\" matching the attached JPEG dimensions. "
                "Use screen_crop(x, y, w, h) to inspect small buttons, icons, menus, or text with a 28px coordinate ruler gutter. "
                "Check visual_diff (changed_anywhere, changed_ratio, changed_near_target) after each action; "
                "if a click or scroll missed (changed_anywhere=false or changed_near_target=false), call screen_crop to zoom in and self-correct. "
                'Verify the final visual state before returning tool="done".'
            )
        elif mode == "axp-cu-default":
            tool_sigs = (
                "screen_crop(x, y, w, h), ui_click(x, y, button?, double?), ui_type(text, press_enter?), "
                "ui_hotkey(keys: [str]), ui_scroll(x, y, clicks), ui_key_press(key, hold_ms?), "
                "shell_exec(command), resource_inspect_state(path), "
                "resource_coherent_exec(command, path?, readiness_command?, verify_command?), "
                "window_list(), window_focus(id?, title?), clipboard_read(), clipboard_write(text)"
            )
            tool_enum = (
                '"screen_crop"|"ui_click"|"ui_type"|"ui_hotkey"|"ui_scroll"|"ui_key_press"|'
                '"shell_exec"|"resource_inspect_state"|"resource_coherent_exec"|'
                '"window_list"|"window_focus"|"clipboard_read"|"clipboard_write"|"done"'
            )
            strategy = (
                "Default AXP-CU core mode (zero plugins): combine compact AT-SPI lines, JPEG screenshots, "
                "screen_crop(x, y, w, h) for small targets, window_list/window_focus for app switching, "
                "resource_inspect_state before mutating files open in desktop apps, and "
                "resource_coherent_exec(command, path?, readiness_command?, verify_command?) instead of raw pkill/kill. "
                "Use shell_exec when it solves or verifies the task directly, or GUI actions when interacting with open apps. "
                'Verify the final state before returning tool="done".'
            )
        elif mode == "axp-cu-hybrid":
            tool_sigs = (
                "ui_click(x, y, button?, double?), ui_type(text, press_enter?), "
                "ui_hotkey(keys: [str]), ui_scroll(x, y, clicks), "
                "ui_a11y_invoke(node_id), ui_a11y_set_value(node_id, text), shell_exec(command), "
                "resource_inspect_state(path), "
                "resource_coherent_exec(command, path?, readiness_command?, verify_command?), "
                "office_inspect_sheet(path, sheet?), "
                "office_edit_cells(path, edits, sheet?), "
                "office_inspect_doc(path, start_block?, max_blocks?), "
                "office_edit_doc(path, edits, reopen?), "
                "office_inspect_slides(path, slide?), "
                "office_edit_slides(path, edits, reopen?), "
                "browser_tabs(), browser_navigate(url, tab_id?), "
                "browser_dom_snapshot(tab_id?, max_nodes?), browser_click(selector, tab_id?), "
                "browser_type(selector, text, press_enter?, tab_id?), browser_eval(expression, tab_id?), "
                "browser_screenshot(tab_id?), browser_wait(selector?, ms?, tab_id?)"
            )
            tool_enum = (
                '"ui_click"|"ui_type"|"ui_hotkey"|"ui_scroll"|"ui_a11y_invoke"|"ui_a11y_set_value"|"shell_exec"|'
                '"resource_inspect_state"|"resource_coherent_exec"|"office_inspect_sheet"|"office_edit_cells"|'
                '"office_inspect_doc"|"office_edit_doc"|"office_inspect_slides"|"office_edit_slides"|'
                '"browser_tabs"|"browser_navigate"|"browser_dom_snapshot"|"browser_click"|'
                '"browser_type"|"browser_eval"|"browser_screenshot"|"browser_wait"|"done"'
            )
            strategy = (
                "Strategy: prefer office_inspect_sheet + office_edit_cells for .xlsx spreadsheets, "
                "office_inspect_doc + office_edit_doc for .docx documents, "
                "and office_inspect_slides + office_edit_slides for .pptx presentations. "
                "For Chrome/web tasks, prefer browser_* CDP tools (browser_tabs, browser_dom_snapshot, "
                "browser_click, browser_type, browser_navigate, browser_eval, browser_wait) instead of pixel clicking or killing Chrome. "
                "Use resource_inspect_state before mutating files open in desktop apps (such as LibreOffice). "
                "NEVER run raw pkill/kill on open desktop apps (Chrome, LibreOffice, etc.); "
                "use resource_coherent_exec(command, path?, readiness_command?, verify_command?) so open apps are closed cleanly, "
                "relaunched with original flags, awaited with readiness_command, and confirmed with verify_command "
                "(e.g., to confirm config/service changes took effect, not just written to disk). "
                "Use shell_exec (bash/python3/gsettings/dconf/etc.) when it solves or verifies the task directly; "
                "if an app already has a file open and you modify it on disk, save/close or use GUI (ui_click/ui_hotkey) "
                "so the saved file reflects your changes. Verify the final state before returning tool=\"done\"."
            )
        else:
            tool_sigs = (
                "ui_click(x, y, button?, double?), ui_type(text, press_enter?), "
                "ui_hotkey(keys: [str]), ui_scroll(x, y, clicks)"
            )
            tool_enum = '"ui_click"|"ui_type"|"ui_hotkey"|"ui_scroll"|"done"'
            if mode == "axp-cu-structured":
                strategy = (
                    "Use the AT-SPI accessibility tree together with the JPEG screenshot to locate UI elements "
                    "accurately, then act with ui_click, ui_type, ui_hotkey, or ui_scroll. "
                    'Verify the final state before returning tool="done".'
                )
            else:
                strategy = 'Verify the final state before returning tool="done".'

        system_prompt = (
            f"You are an Ubuntu 22.04 desktop agent controlling a live VM via AXP ({mode}).\n"
            f"Tools (compact axp.index): {json.dumps(idx_json)}\n"
            f"Tool signatures: {tool_sigs}.\n"
            f'Return JSON: {{"tool": {tool_enum}, "args": {{...}}}}.\n'
            f"{strategy}"
        )

        history: list[str] = []
        last_obs: str | None = None
        last_visual_diff: dict[str, Any] | None = None
        pending_crop: tuple[bytes, str, dict[str, Any]] | None = None
        a11y_seq: int | None = None
        scene_seq: int | None = None
        need_jpeg = True
        for step in range(1, max_steps + 1):
            steps = step
            obs_t0 = time.monotonic()
            pending_jpeg, screen_unchanged = capture_jpeg() if (always_jpeg or need_jpeg) else (None, False)
            need_jpeg = False
            if screen_unchanged:
                screen_skipped_model_uploads += 1
                screen_section = "[screen unchanged since last step]\n"
            else:
                screen_section = ""
            if mode == "axp-cu-visual-sota":
                if last_image_width is not None and last_image_height is not None:
                    screen_section += (
                        f"Screen image dimensions: {last_image_width}x{last_image_height} "
                        f"(frame_seq={last_frame_seq}; use coord_space=\"image\").\n"
                    )
                if pending_crop is not None:
                    _crop_bytes, _crop_mime, crop_meta = pending_crop
                    screen_section += (
                        f"Attached zoomed screen_crop PNG (with {crop_meta.get('gutter_px', 28)}px ruler gutter): "
                        f"{json.dumps(crop_meta)}\n"
                    )
                if last_visual_diff is not None:
                    vd_line = (
                        f"visual_diff: changed={last_visual_diff.get('changed_anywhere')} "
                        f"ratio={last_visual_diff.get('changed_ratio')} "
                        f"near={last_visual_diff.get('changed_near_target')}"
                    )
                    if (
                        last_visual_diff.get("changed_anywhere") is False
                        or last_visual_diff.get("changed_near_target") is False
                    ):
                        vd_line += (
                            " -> WARNING: little/no change near target; use screen_crop(x, y, w, h) "
                            "to zoom in and inspect exact coordinates before retrying."
                        )
                    screen_section += vd_line + "\n"

            scene_section = ""
            if use_scene and mode in ("axp-cu-visual-sota", "axp-cu-structured", "axp-cu-default", "axp-cu-hybrid"):
                try:
                    scene_uri = (
                        "desktop://scene?format=lines&ocr=auto"
                        if scene_seq is None
                        else f"desktop://scene?format=lines&ocr=auto&since={scene_seq}"
                    )
                    scene_resp = axp_rpc(
                        "state.read",
                        {"session_id": session_id, "cap_token": cap_token, "uri": scene_uri},
                        timeout=20,
                    )
                    if isinstance(scene_resp, str):
                        scene_resp = json.loads(scene_resp)
                    s_entry = scene_resp.get("value", scene_resp) if isinstance(scene_resp, dict) else scene_resp
                    if isinstance(s_entry, dict) and s_entry.get("unchanged") is True:
                        a11y_unchanged_hits += 1
                        if "seq" in s_entry:
                            scene_seq = s_entry["seq"]
                        scene_section = "scene: unchanged\n"
                    elif isinstance(s_entry, dict) and isinstance(s_entry.get("text"), str) and s_entry["text"].strip():
                        if "seq" in s_entry:
                            scene_seq = s_entry["seq"]
                        s_text = s_entry["text"].strip()
                        if len(s_text) > 3000:
                            s_text = s_text[:3000] + "...[truncated]"
                        scene_section = f"Desktop UI scene (compartments + ranked elements):\n{s_text}\n"
                except Exception:
                    scene_section = ""

            a11y_section = ""
            if use_a11y and not scene_section:
                delta_uri = (
                    "desktop://a11y/compact?format=lines"
                    if a11y_seq is None
                    else f"desktop://a11y/delta?since={a11y_seq}&format=lines"
                )
                try:
                    delta_resp = axp_rpc(
                        "state.read",
                        {"session_id": session_id, "cap_token": cap_token, "uri": delta_uri},
                        timeout=15,
                    )
                    if isinstance(delta_resp, str):
                        delta_resp = json.loads(delta_resp)
                    entry = delta_resp.get("value", delta_resp) if isinstance(delta_resp, dict) else delta_resp
                    if isinstance(entry, dict) and entry.get("unchanged") is True:
                        a11y_unchanged_hits += 1
                        if "seq" in entry:
                            a11y_seq = entry["seq"]
                        a11y_section = "a11y: unchanged\n"
                    elif isinstance(entry, dict):
                        if "seq" in entry:
                            a11y_seq = entry["seq"]
                        raw_text = entry.get("text")
                        if isinstance(raw_text, str):
                            a11y_text = raw_text[:4000] + ("...[truncated]" if len(raw_text) > 4000 else "")
                        else:
                            a11y_text = _compact_a11y(entry.get("snapshot", entry), limit=4000)
                        a11y_section = f"Desktop a11y state:\n{a11y_text}\n"
                    else:
                        a11y_text = _compact_a11y(entry, limit=4000)
                        a11y_section = f"Desktop a11y state: {a11y_text}\n"
                except Exception:
                    try:
                        a11y = axp_rpc(
                            "state.read",
                            {"session_id": session_id, "cap_token": cap_token, "uri": "desktop://a11y"},
                            timeout=15,
                        )
                        a11y_text = _compact_a11y(a11y, limit=4000)
                    except Exception as e:
                        a11y_text = json.dumps({"error": str(e)})
                    a11y_section = f"Desktop a11y state: {a11y_text}\n"

            # The latest step is shown with its full result.
            hist_text = recent_steps(history[:-1] + [last_obs] if last_obs else history)
            prompt = (
                f"Task: {instruction}\n"
                f"Step {step}/{max_steps}.\n"
                f"{screen_section}"
                f"{scene_section}"
                f"{a11y_section}"
                f"Previous steps:\n{hist_text}\n"
            )
            obs_ms += (time.monotonic() - obs_t0) * 1000.0

            llm_t0 = time.monotonic()
            extra_imgs: list[tuple[bytes, str]] | None = None
            if pending_crop is not None:
                crop_bytes, crop_mime, _ = pending_crop
                if pending_jpeg is None:
                    act, pt, ct, ot, tht, tt, mpb = call_gemini(
                        model,
                        api_key,
                        prompt,
                        image_bytes=crop_bytes,
                        image_mime=crop_mime,
                        system_prompt=system_prompt,
                    )
                else:
                    extra_imgs = [(crop_bytes, crop_mime)]
                    act, pt, ct, ot, tht, tt, mpb = call_gemini(
                        model,
                        api_key,
                        prompt,
                        image_bytes=pending_jpeg,
                        image_mime="image/jpeg",
                        extra_images=extra_imgs,
                        system_prompt=system_prompt,
                    )
                pending_crop = None
            else:
                act, pt, ct, ot, tht, tt, mpb = call_gemini(
                    model,
                    api_key,
                    prompt,
                    image_bytes=pending_jpeg,
                    image_mime="image/jpeg",
                    system_prompt=system_prompt,
                )
            llm_ms += (time.monotonic() - llm_t0) * 1000.0
            prompt_toks += pt
            cached_toks += ct
            out_toks += ot
            thoughts_toks += tht
            total_toks += tt
            model_payload_bytes += mpb

            if not isinstance(act, dict) or (not act.get("tool") and act.get("done") is not True):
                print(f"  [{mode} step {step}] invalid JSON -> retrying", flush=True)
                last_obs = (
                    f"step {step}: Invalid/empty JSON response. Return ONLY valid JSON: "
                    f'{{"tool": {tool_enum}, "args": {{...}}}}'
                )
                history.append(last_obs)
                continue

            tool = "done" if act.get("done") is True and not act.get("tool") else str(act.get("tool"))
            if tool == "done":
                print(f"  [{mode} step {step}] done", flush=True)
                break
            args = act.get("args", {})
            if not isinstance(args, dict):
                args = {}
            if mode == "axp-cu-visual-sota":
                args = dict(args)
                if tool == "screen_crop":
                    args.setdefault("coord_space", "image")
                    args.setdefault("grid", True)
                    if last_frame_seq is not None:
                        args.setdefault("frame_seq", last_frame_seq)
                        args.setdefault("allow_recapture", True)
                elif tool == "ui_click":
                    args.setdefault("coord_space", "image")
                    if last_frame_seq is not None:
                        args.setdefault("frame_seq", last_frame_seq)
                    args.setdefault("stale_mode", "structural")
                    args.setdefault("verify_visual", True)
                    args.setdefault("echo_crop", False)
                elif tool == "ui_mouse_drag":
                    args.setdefault("coord_space", "image")
                    if last_frame_seq is not None:
                        args.setdefault("frame_seq", last_frame_seq)
                    args.setdefault("verify_visual", True)
                elif tool == "ui_scroll":
                    args.setdefault("coord_space", "image")
                    if last_frame_seq is not None:
                        args.setdefault("frame_seq", last_frame_seq)
                    args.setdefault("stale_mode", "structural")
                    args.setdefault("verify_visual", True)
                elif tool == "ui_type":
                    args.setdefault("mode", "auto")
                    args.setdefault("verify_visual", True)
                elif tool in ("ui_hotkey", "ui_key_press"):
                    args.setdefault("verify_visual", True)
                if (
                    args.get("coord_space") == "image"
                    and last_image_width is not None
                    and last_image_height is not None
                ):
                    args.setdefault("image_width", last_image_width)
                    args.setdefault("image_height", last_image_height)
            elif tool in ("ui_click", "ui_scroll") and last_frame_seq is not None and "frame_seq" not in args:
                args = {**args, "frame_seq": last_frame_seq}
            exec_t0 = time.monotonic()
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
                if isinstance(job_res, dict):
                    if "result" in job_res and job_res["result"] is not None:
                        result_obj = job_res["result"]
                    elif "error" in job_res and job_res["error"] is not None:
                        result_obj = {"error": job_res["error"]}
                    elif job_res.get("status") == "failed":
                        result_obj = {"error": job_res.get("message") or job_res}
                    else:
                        result_obj = job_res.get("result")
                else:
                    result_obj = job_res
                budget = 6000 if tool in (
                    "office_inspect_sheet",
                    "office_inspect_doc",
                    "resource_inspect_state",
                    "browser_dom_snapshot",
                    "browser_tabs",
                    "browser_eval",
                ) else 1600
                if mode == "axp-cu-visual-sota" and isinstance(result_obj, dict):
                    if tool == "screen_crop" and isinstance(result_obj.get("base64"), str):
                        crop_bytes = base64.b64decode(result_obj["base64"])
                        crop_mime = str(result_obj.get("mime_type") or "image/png")
                        crop_meta = {k: v for k, v in result_obj.items() if k != "base64"}
                        pending_crop = (crop_bytes, crop_mime, crop_meta)
                        last_visual_diff = None
                        obs_summary = json.dumps(crop_meta)[:budget]
                    else:
                        vd = result_obj.get("visual_diff")
                        if isinstance(vd, dict):
                            last_visual_diff = {
                                "changed_anywhere": vd.get("changed_anywhere"),
                                "changed_ratio": vd.get("changed_ratio"),
                                "changed_near_target": vd.get("changed_near_target"),
                                "settled_ms": vd.get("settled_ms"),
                            }
                            compact_res = {k: v for k, v in result_obj.items() if k != "visual_diff"}
                            compact_res["visual_diff"] = last_visual_diff
                            obs_summary = json.dumps(compact_res)[:budget]
                        else:
                            last_visual_diff = None
                            obs_summary = json.dumps(result_obj)[:budget]
                else:
                    obs_summary = json.dumps(result_obj)[:budget]
            except Exception as e:
                if mode == "axp-cu-visual-sota":
                    last_visual_diff = None
                obs_summary = f"error: {e}"[:1600]
            if "stale_target" in obs_summary:
                need_jpeg = True
            if tool in ("ui_click", "ui_mouse_drag", "ui_type", "ui_hotkey", "ui_key_press", "ui_scroll"):
                time.sleep(INPUT_SETTLE_S)
                need_jpeg = True
            elif tool == "screen_crop":
                time.sleep(0.05)
            else:
                time.sleep(0.15)
            exec_ms += (time.monotonic() - exec_t0) * 1000.0
            print(f"  [{mode} step {step}] {tool}({json.dumps(args)[:120]}) -> {obs_summary[:140]}", flush=True)
            args_str = json.dumps(args)[:200]
            last_obs = f"step {step}: {tool}({args_str}) -> {obs_summary}"
            history.append(f"step {step}: {tool}({args_str}) -> {obs_summary[:400]}")
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()

    eval_t0 = time.monotonic()
    score = float(env.evaluate())
    eval_ms = (time.monotonic() - eval_t0) * 1000.0
    wall_s = time.monotonic() - t0
    wall_ms = wall_s * 1000.0
    other_ms = max(0.0, wall_ms - (reset_ms + obs_ms + llm_ms + exec_ms + eval_ms))
    agent_s = (obs_ms + llm_ms + exec_ms + other_ms) / 1000.0
    return TaskResult(
        mode=mode,
        domain=domain,
        task_id=str(task_cfg.get("id", "unknown")),
        score=score,
        agent_s=round(agent_s, 4),
        wall_s=round(wall_s, 4),
        steps=steps,
        prompt_tokens=prompt_toks,
        output_tokens=out_toks,
        wire_bytes=axp_wire_bytes,
        reset_ms=round(reset_ms, 2),
        obs_ms=round(obs_ms, 2),
        llm_ms=round(llm_ms, 2),
        exec_ms=round(exec_ms, 2),
        eval_ms=round(eval_ms, 2),
        other_ms=round(other_ms, 2),
        screen_304_hits=screen_304_hits,
        axp_wire_bytes=axp_wire_bytes,
        model_payload_bytes=model_payload_bytes,
        a11y_unchanged_hits=a11y_unchanged_hits,
        screen_skipped_model_uploads=screen_skipped_model_uploads,
        cached_tokens=cached_toks,
        thoughts_tokens=thoughts_toks,
        tokens=total_toks,
        repeat=repeat,
    )


def print_summary(results: list[TaskResult]) -> None:
    print(
        "\nMode              | Avg Score | Pass (>=1.0) | Agent(s) | Wall(s) | Reset(ms) | Obs(ms) | LLM(ms) | Exec(ms) | Eval(ms) | Other(ms) | Steps/task | 304/task | SkipImg | A11yHit | Tok/task | AXPWire/t  | ModelPay/t | vs Old CU (660s) | vs Skydive (120s)"
    )
    print("-" * 234)
    mode_order = ["visual-cu", "axp-cu-visual-sota", "axp-cu-streaming", "axp-cu-structured", "axp-cu-default", "axp-cu-hybrid"]
    seen = set(mode_order)
    for r in results:
        if r.mode not in seen:
            mode_order.append(r.mode)
            seen.add(r.mode)
    for mode in mode_order:
        rows = [r for r in results if r.mode == mode]
        if not rows:
            continue
        total = len(rows)
        avg_score = sum(r.score for r in rows) / total
        passed = sum(1 for r in rows if r.score >= 1.0)
        rows = [r for r in rows if not r.error]
        if not rows:
            print(f"{mode:<17} | {avg_score:>9.3f} | {passed:>5}/{total:<6} | every run crashed")
            continue
        n = len(rows)
        mean_agent_s = sum(r.agent_s for r in rows) / n
        mean_wall_s = sum(r.wall_s for r in rows) / n
        mean_reset = sum(r.reset_ms for r in rows) / n
        mean_obs = sum(r.obs_ms for r in rows) / n
        mean_llm = sum(r.llm_ms for r in rows) / n
        mean_exec = sum(r.exec_ms for r in rows) / n
        mean_eval = sum(r.eval_ms for r in rows) / n
        mean_other = sum(r.other_ms for r in rows) / n
        steps = sum(r.steps for r in rows) / n
        hits_304 = sum(r.screen_304_hits for r in rows) / n
        skip_img = sum(r.screen_skipped_model_uploads for r in rows) / n
        a11y_hits = sum(r.a11y_unchanged_hits for r in rows) / n
        toks = sum(r.prompt_tokens + r.output_tokens for r in rows) / n
        wbytes = sum(r.axp_wire_bytes or r.wire_bytes for r in rows) / n
        mpbytes = sum(r.model_payload_bytes for r in rows) / n
        vs_old = 660.0 / max(mean_wall_s, 0.01)
        vs_sky = 120.0 / max(mean_wall_s, 0.01)
        print(
            f"{mode:<17} | {avg_score:>9.3f} | {passed:>5}/{total:<6} | {mean_agent_s:>8.2f} | {mean_wall_s:>7.2f} | "
            f"{mean_reset:>9.0f} | {mean_obs:>7.0f} | {mean_llm:>7.0f} | {mean_exec:>8.0f} | {mean_eval:>8.0f} | {mean_other:>9.0f} | "
            f"{steps:>10.1f} | {hits_304:>8.1f} | {skip_img:>7.1f} | {a11y_hits:>7.1f} | {toks:>8.0f} | {wbytes:>10.0f} | {mpbytes:>10.0f} | {vs_old:>14.2f}x | {vs_sky:>15.2f}x"
        )


def main() -> int:
    parser = argparse.ArgumentParser(description="Real OSWorld 2.1 benchmark runner")
    parser.add_argument(
        "--mode",
        choices=[
            "visual-cu",
            "axp-cu-streaming",
            "axp-cu-structured",
            "axp-cu-default",
            "axp-cu-hybrid",
            "axp-cu-visual-sota",
            "axp-cu",
            "matched",
            "three-way",
            "ablation",
            "visual-ablation",
            "all",
        ],
        default="all",
    )
    parser.add_argument("--model", default="gemini-4-hydrogen")
    parser.add_argument("--tasks", type=int, default=5)
    parser.add_argument("--task-ids", nargs="*", default=None)
    parser.add_argument("--task-id", dest="task_id_filters", action="append", default=None)
    parser.add_argument("--max-steps", type=int, default=15)
    parser.add_argument("--repeats", type=int, default=1, help="Number of repeats per (task, mode)")
    parser.add_argument("--axp-bin", default="/data/Projects/axp-cu/target/release/axp-cu-server")
    parser.add_argument(
        "--ocr-models-dir",
        default="/data/Projects/axp-bench/.cache/ocr-models",
        help="Optional directory with PP-OCRv6 models (passed to axp-cu-server --ocr-models-dir if present)",
    )
    parser.add_argument("--ocr-tier", choices=["tiny", "small"], default="tiny")
    parser.add_argument("--no-scene", action="store_true", help="Disable desktop://scene state reads")
    parser.add_argument(
        "--nogdrive",
        action="store_true",
        help="Select tasks round-robin across all 10 OSWorld domains from test_nogdrive.json",
    )
    parser.add_argument("--output", default=None)
    parser.add_argument(
        "--resume",
        action="store_true",
        help="Load completed results from --output and skip completed (mode, domain, task_id, repeat) runs",
    )
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be >= 1")

    api_key = os.environ.get("GEMINI_API_KEY") or os.environ.get("GOOGLE_API_KEY") or ""
    if not api_key:
        print("Error: GEMINI_API_KEY or GOOGLE_API_KEY must be set", file=sys.stderr)
        return 1

    tasks = discover_tasks(args.tasks, args.task_ids, args.task_id_filters, nogdrive=args.nogdrive)
    if not tasks:
        print("Error: no OSWorld tasks found", file=sys.stderr)
        return 1

    if args.mode in ("all", "ablation"):
        modes = ["visual-cu", "axp-cu-streaming", "axp-cu-structured", "axp-cu-hybrid"]
    elif args.mode == "visual-ablation":
        modes = ["visual-cu", "axp-cu-visual-sota"]
    elif args.mode == "matched":
        modes = ["visual-cu", "axp-cu-hybrid"]
    elif args.mode == "three-way":
        modes = ["visual-cu", "axp-cu-default", "axp-cu-hybrid"]
    elif args.mode == "axp-cu":
        modes = ["axp-cu-hybrid"]
    else:
        modes = [args.mode]

    results: list[TaskResult] = []
    completed: set[tuple[str, str, str, int]] = set()
    if args.resume and args.output and os.path.exists(args.output):
        with open(args.output, encoding="utf-8") as f:
            raw_text = f.read().strip()
        raw_records = json.loads(raw_text) if raw_text else []
        if isinstance(raw_records, list):
            for rec in raw_records:
                if not isinstance(rec, dict) or rec.get("error"):
                    continue
                score_val = rec.get("score")
                if score_val is None or isinstance(score_val, bool):
                    continue
                try:
                    score_f = float(score_val)
                except (TypeError, ValueError):
                    continue
                if math.isnan(score_f):
                    continue
                mode_val = rec.get("mode")
                domain_val = rec.get("domain")
                task_id_val = rec.get("task_id")
                if not mode_val or not domain_val or not task_id_val:
                    continue
                wire_val = int(rec.get("axp_wire_bytes", rec.get("wire_bytes", 0)))
                repeat_val = int(rec.get("repeat", 1))
                tr = TaskResult(
                    mode=str(mode_val),
                    domain=str(domain_val),
                    task_id=str(task_id_val),
                    score=score_f,
                    agent_s=float(rec.get("agent_s", 0.0)),
                    wall_s=float(rec.get("wall_s", 0.0)),
                    steps=int(rec.get("steps", 0)),
                    prompt_tokens=int(rec.get("prompt_tokens", 0)),
                    output_tokens=int(rec.get("output_tokens", 0)),
                    wire_bytes=wire_val,
                    reset_ms=float(rec.get("reset_ms", 0.0)),
                    obs_ms=float(rec.get("obs_ms", 0.0)),
                    llm_ms=float(rec.get("llm_ms", 0.0)),
                    exec_ms=float(rec.get("exec_ms", 0.0)),
                    eval_ms=float(rec.get("eval_ms", 0.0)),
                    other_ms=float(rec.get("other_ms", 0.0)),
                    screen_304_hits=int(rec.get("screen_304_hits", 0)),
                    axp_wire_bytes=wire_val,
                    model_payload_bytes=int(rec.get("model_payload_bytes", 0)),
                    a11y_unchanged_hits=int(rec.get("a11y_unchanged_hits", 0)),
                    screen_skipped_model_uploads=int(rec.get("screen_skipped_model_uploads", 0)),
                    cached_tokens=int(rec.get("cached_tokens", 0)),
                    thoughts_tokens=int(rec.get("thoughts_tokens", 0)),
                    tokens=int(rec.get("tokens", 0)),
                    repeat=repeat_val,
                )
                results.append(tr)
                completed.add((tr.mode, tr.domain, tr.task_id, tr.repeat))
        print(f"[resume] loaded {len(results)} completed results from {args.output}", flush=True)

    loaded_tasks: list[tuple[str, Path, dict[str, Any]]] = []
    for domain, task_path in tasks:
        with open(task_path, encoding="utf-8") as f:
            loaded_tasks.append((domain, task_path, json.load(f)))

    def _flush_results() -> None:
        if args.output:
            tmp_path = f"{args.output}.tmp"
            with open(tmp_path, "w", encoding="utf-8") as f:
                json.dump([asdict(r) for r in results], f, indent=2)
            os.replace(tmp_path, args.output)

    has_pending = any(
        (mode, domain, str(task_cfg.get("id", "unknown")), repeat) not in completed
        for repeat in range(1, args.repeats + 1)
        for domain, _task_path, task_cfg in loaded_tasks
        for mode in modes
    )

    if has_pending:
        env = DesktopEnv(
            provider_name="docker",
            os_type="Ubuntu",
            action_space="pyautogui",
            require_a11y_tree=True,
            headless=True,
        )
        try:
            for repeat in range(1, args.repeats + 1):
                rep_prefix = f"[rep {repeat}/{args.repeats}] " if args.repeats > 1 else ""
                for domain, task_path, task_cfg in loaded_tasks:
                    task_id = str(task_cfg.get("id", "unknown"))
                    for mode in modes:
                        if (mode, domain, task_id, repeat) in completed:
                            print(
                                f"{rep_prefix}[{mode}] {domain}/{task_id}: already completed, skipping",
                                flush=True,
                            )
                            continue
                        try:
                            if mode == "visual-cu":
                                res = run_visual_cu(
                                    env,
                                    task_cfg,
                                    domain,
                                    args.model,
                                    api_key,
                                    args.max_steps,
                                    repeat=repeat,
                                )
                            else:
                                res = run_axp_cu(
                                    env,
                                    task_cfg,
                                    domain,
                                    args.model,
                                    api_key,
                                    args.max_steps,
                                    args.axp_bin,
                                    mode=mode,
                                    repeat=repeat,
                                    ocr_models_dir=args.ocr_models_dir,
                                    ocr_tier=args.ocr_tier,
                                    use_scene=not args.no_scene,
                                )
                            results.append(res)
                            completed.add((res.mode, res.domain, res.task_id, res.repeat))
                            print(
                                f"{rep_prefix}[{res.mode}] {res.domain}/{res.task_id}: score={res.score:.2f} "
                                f"agent={res.agent_s:.2f}s wall={res.wall_s:.2f}s "
                                f"(reset={res.reset_ms:.0f}ms obs={res.obs_ms:.0f}ms llm={res.llm_ms:.0f}ms "
                                f"exec={res.exec_ms:.0f}ms eval={res.eval_ms:.0f}ms other={res.other_ms:.0f}ms) "
                                f"steps={res.steps} 304={res.screen_304_hits} skip_img={res.screen_skipped_model_uploads} "
                                f"a11y_hit={res.a11y_unchanged_hits} tok={res.prompt_tokens + res.output_tokens} "
                                f"axp_wire={res.axp_wire_bytes} model_payload={res.model_payload_bytes}"
                            )
                        except Exception as exc:
                            print(
                                f"{rep_prefix}[{mode}] {domain}/{task_cfg.get('id', task_path.stem)}: task failed ({exc})",
                                file=sys.stderr,
                                flush=True,
                            )
                            results.append(
                                failed_result(
                                    mode, domain, task_id, repeat, f"{type(exc).__name__}: {exc}"
                                )
                            )
                        finally:
                            _flush_results()
        finally:
            env.close()
    else:
        print("[resume] all requested (mode, domain, task_id, repeat) runs already completed", flush=True)

    print_summary(results)
    _flush_results()

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
