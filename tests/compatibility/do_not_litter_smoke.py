"""Exercise the real downstream client against an explicitly isolated LocalAiMux fixture."""
import concurrent.futures
import json
import os
import threading
import time
import unittest
from datetime import UTC, datetime
from urllib.parse import urlsplit
from unittest.mock import patch

import httpx

from zhijian.ai.interface_contract import InterfaceCapabilities, validate_mux_catalogs
from zhijian.ai.reliability import AIProviderError, ModelReliabilityPolicy, classify_provider_error
from zhijian.providers import llm


BASE = os.environ["LOCALMUX_TEST_BASE_URL"]
KEY = os.environ["LOCALMUX_TEST_API_KEY"]
parsed = urlsplit(BASE)
if not (
    parsed.scheme == "http"
    and parsed.hostname == "127.0.0.1"
    and parsed.port is not None
    and parsed.port >= 1024
    and parsed.port != 8317
    and parsed.path == "/v1"
    and not (parsed.username or parsed.password or parsed.query or parsed.fragment)
    and KEY.startswith("lmx_test_")
):
    raise SystemExit("Use a synthetic key and isolated literal loopback port.")
MESSAGES = [{"role": "user", "content": "Extract entities grounded in segment-1: Synthetic Market."}]


def provider(model, *, json_support="UNSUPPORTED", key=KEY):
    capabilities = InterfaceCapabilities(
        model=model, base_url=BASE, sampled_at=datetime.now(UTC).isoformat(),
        json_object=json_support, usage="SUPPORTED", finish_reason="SUPPORTED",
    )
    return llm.OpenAICompatibleProvider(
        "localmux-fixture", BASE, key, timeout=5,
        connection_type="LOCAL_ROUTER", interface_capabilities=capabilities,
    )


def classified_requests(model):
    """Capture actual wire attempts via the current downstream retry policy."""
    observed = []
    post = llm._post

    def record(*args, **kwargs):
        response = post(*args, **kwargs)
        observed.append((response.status_code, response.headers.get("x-should-retry")))
        return response

    client = llm.FallbackLLMProvider(
        provider(model), model, None, None,
        primary_reliability=ModelReliabilityPolicy("STANDARD", retry_count=1),
        max_attempts=2, sleeper=lambda _seconds: None,
    )
    with patch.object(llm, "_post", record):
        try:
            client.generate_text(MESSAGES, model=model)
        except AIProviderError as error:
            return error, observed
    raise AssertionError("synthetic error unexpectedly succeeded")


class DownstreamAcceptance(unittest.TestCase):
    def test_catalog_extraction_usage_and_request_correlation(self):
        headers = {"Authorization": f"Bearer {KEY}"}
        with httpx.Client(trust_env=False, timeout=5, headers=headers) as transport:
            models = transport.get(f"{BASE}/models").raise_for_status().json()["data"]
            interfaces = transport.get(BASE.removesuffix("/v1") + "/api/chat/models").raise_for_status().json()["data"]
        self.assertIn("fixture/extract", validate_mux_catalogs(models, interfaces))
        model = "fixture/extract"
        result = provider(model).generate_json(MESSAGES, model=model)
        self.assertEqual(json.loads(result.content)["places"], [
            {"name": "Synthetic Market", "evidence_ids": ["segment-1"]},
        ])
        self.assertEqual(result.metadata["usage_source"], "REPORTED")
        self.assertEqual(result.usage["prompt_tokens"], 2)
        self.assertTrue(result.metadata["request_id"].startswith("req_"))
        self.assertEqual(result.metadata["finish_reason"], "stop")

    def test_strict_json_rejection_and_revoked_key(self):
        model = "fixture/extract"
        strict = provider(model, json_support="SUPPORTED")
        with self.assertRaises(httpx.HTTPStatusError) as failure:
            strict.generate_json(MESSAGES, model=model)
        error = failure.exception
        self.assertEqual(error.response.status_code, 400)
        self.assertEqual(error.response.json()["error"]["code"], "LMX_UNSUPPORTED_PARAMETER")
        self.assertFalse(error.response.json()["error"]["upstream_dispatched"])
        self.assertEqual(classify_provider_error(error).code, "AI_PROVIDER_INTERFACE_INVALID")

        with self.assertRaises(httpx.HTTPStatusError) as failure:
            provider(model, key=KEY + "_revoked").generate_text(MESSAGES, model=model)
        error = failure.exception.response
        self.assertEqual(error.status_code, 403)
        self.assertFalse(error.json()["error"]["upstream_dispatched"])

    def test_free_without_evidence_fails_closed(self):
        with self.assertRaises(httpx.HTTPStatusError) as failure:
            provider("free").generate_text(MESSAGES, model="free")
        error = failure.exception.response
        self.assertEqual(error.status_code, 429)
        self.assertEqual(error.json()["error"]["code"], "LMX_FREE_POOL_EXHAUSTED")
        self.assertFalse(error.json()["error"]["upstream_dispatched"])

    def test_long_request_cancel_releases_synthetic_gateway(self):
        def active_tasks():
            response = httpx.get(BASE.removesuffix("/v1") + "/api/health", trust_env=False, timeout=2)
            return response.raise_for_status().json()["active_tasks"]

        cancelled = threading.Event()

        def cancel_check():
            if cancelled.is_set():
                raise RuntimeError("synthetic downstream cancellation")

        model = "fixture/wait"
        client = provider(model)
        client.cancel_check = cancel_check
        with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
            transaction = pool.submit(client.generate_text, MESSAGES, model=model)
            limit = time.monotonic() + 2
            while not active_tasks() and time.monotonic() < limit:
                time.sleep(0.01)
            try:
                self.assertGreater(active_tasks(), 0)
            finally:
                cancelled.set()
            with self.assertRaisesRegex(RuntimeError, "synthetic downstream cancellation"):
                transaction.result(timeout=3)
        limit = time.monotonic() + 2
        while active_tasks() and time.monotonic() < limit:
            time.sleep(0.01)
        self.assertEqual(active_tasks(), 0)

    def test_dispatched_timeout_is_never_retried(self):
        error, observed = classified_requests("timeout-fixture/one")
        self.assertEqual(error.code, "AI_PROVIDER_TIMEOUT")
        self.assertEqual(observed, [(504, "false")])

    def test_post_dispatch_persistence_failure_is_never_retried(self):
        error, observed = classified_requests("fixture/persist-fail")
        self.assertEqual(error.cause.response.json()["error"]["adapter_dispatched"], True)
        self.assertEqual(observed, [(500, "false")], f"downstream attempts: {observed}")


if __name__ == "__main__":
    unittest.main(verbosity=2)
