"""Drop-in OSWorld 2.1 Python agent adapter backed by an AXP HTTP JSON-RPC server.

Uses only Python 3.12 stdlib (urllib.request, json, os, time).
"""

from __future__ import annotations

import json
import os
import urllib.error
import urllib.request
from typing import Any


class AxpOsworldAgent:
    """Upstream xlang-ai/OSWorld agent interface (`reset`, `predict`)."""

    def __init__(
        self,
        axp_url: str | None = None,
        axp_token: str | None = None,
        gemini_api_key: str | None = None,
        model: str = "gemini-3.5-flash-lite",
        max_turns: int = 8,
        wait_ms: int = 10_000,
    ) -> None:
        self.axp_url = (axp_url or os.environ.get("AXP_URL", "http://127.0.0.1:8080/rpc")).rstrip("/")
        self.axp_token = axp_token or os.environ.get("AXP_TOKEN", "")
        self.gemini_api_key = gemini_api_key or os.environ.get("GEMINI_API_KEY", "")
        self.model = model
        self.max_turns = max_turns
        self.wait_ms = wait_ms

        self._rpc_id = 0
        self._session_id: str | None = None
        self._index_cache: list[dict[str, Any]] = []
        self._history: list[dict[str, Any]] = []
        self._turn = 0

    def reset(self, _logger: Any = None) -> None:
        self._session_id = None
        self._index_cache = []
        self._history = []
        self._turn = 0

    def _axp_rpc(self, method: str, params: dict[str, Any] | None = None) -> dict[str, Any]:
        self._rpc_id += 1
        payload = {
            "jsonrpc": "2.0",
            "id": self._rpc_id,
            "method": method,
            "params": params or {},
        }
        headers = {"Content-Type": "application/json"}
        if self.axp_token:
            headers["Authorization"] = f"Bearer {self.axp_token}"
        req = urllib.request.Request(
            self.axp_url,
            data=json.dumps(payload).encode("utf-8"),
            headers=headers,
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=30) as resp:
            data = json.loads(resp.read().decode("utf-8"))
        if "error" in data and data["error"] is not None:
            raise RuntimeError(f"AXP RPC error ({method}): {data['error']}")
        return data.get("result", {})

    def _ensure_session(self) -> None:
        if self._session_id is not None:
            return
        res = self._axp_rpc("session.open", {"client": "osworld-2.1"})
        self._session_id = res.get("session_id")
        idx = self._axp_rpc("axp.index", {"limit": 100})
        self._index_cache = idx.get("tools", [])

    def _gemini_step(self, system_prompt: str, contents: list[dict[str, Any]]) -> dict[str, Any]:
        if not self.gemini_api_key:
            return {"action": "done", "summary": "No GEMINI_API_KEY configured"}
        url = (
            f"https://generativelanguage.googleapis.com/v1beta/models/"
            f"{self.model}:generateContent"
        )
        body = {
            "systemInstruction": {"parts": [{"text": system_prompt}]},
            "contents": contents,
            "generationConfig": {
                "temperature": 0.0,
                "maxOutputTokens": 512,
                "responseMimeType": "application/json",
                "responseSchema": {
                    "type": "OBJECT",
                    "properties": {
                        "action": {"type": "STRING", "enum": ["tool", "describe", "done"]},
                        "tool_name": {"type": "STRING"},
                        "arguments_json": {"type": "STRING"},
                        "summary": {"type": "STRING"},
                    },
                    "required": ["action"],
                },
            },
        }
        req = urllib.request.Request(
            url,
            data=json.dumps(body).encode("utf-8"),
            headers={
                "Content-Type": "application/json",
                "x-goog-api-key": self.gemini_api_key,
            },
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=30) as resp:
            raw = json.loads(resp.read().decode("utf-8"))
        text = raw["candidates"][0]["content"]["parts"][0]["text"]
        return json.loads(text)

    def predict(self, instruction: str, obs: dict[str, Any]) -> tuple[str, list[str]]:
        """Execute one OSWorld control step and return (response_text, actions)."""
        if self._turn >= self.max_turns:
            return ("max_turns reached", ["DONE"])

        self._ensure_session()
        self._turn += 1

        index_lines = "\n".join(
            f"- {t.get('name')}: {t.get('summary', '')}" for t in self._index_cache
        )
        system_prompt = (
            "You are an OSWorld 2.1 agent controlling the environment via AXP.\n"
            f"Available tools (axp.index):\n{index_lines}\n"
            'Respond with JSON: {"action": "tool"|"describe"|"done", '
            '"tool_name": "...", "arguments_json": "{...}", "summary": "..."}.'
        )

        if not self._history:
            obs_keys = sorted(obs.keys()) if isinstance(obs, dict) else []
            self._history.append(
                {
                    "role": "user",
                    "parts": [{"text": f"Task: {instruction}\nObservation keys: {obs_keys}"}],
                }
            )

        decision = self._gemini_step(system_prompt, self._history)
        self._history.append({"role": "model", "parts": [{"text": json.dumps(decision)}]})

        action = decision.get("action", "done")
        if action == "done":
            return (decision.get("summary", "done"), ["DONE"])

        tool_name = decision.get("tool_name", "")
        if action == "describe":
            desc = self._axp_rpc("axp.describe", {"name": tool_name})
            self._history.append(
                {"role": "user", "parts": [{"text": f"axp.describe({tool_name}): {json.dumps(desc)}"}]}
            )
            return (f"described {tool_name}", ["WAIT"])

        raw_args = decision.get("arguments_json") or "{}"
        try:
            args = json.loads(raw_args)
        except json.JSONDecodeError:
            args = {}

        job_res = self._axp_rpc(
            "job.start",
            {
                "session_id": self._session_id,
                "tool": tool_name,
                "arguments": args,
                "wait_ms": self.wait_ms,
            },
        )
        self._history.append(
            {
                "role": "user",
                "parts": [{"text": f"Tool {tool_name} result: {json.dumps(job_res)}"}],
            }
        )
        return (f"executed {tool_name}", ["WAIT"])
