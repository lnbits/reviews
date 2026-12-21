"""Exercise the actual LNbits extension manager in a disposable FakeWallet server."""

import asyncio
import hashlib
import json
import os
from pathlib import Path
import secrets
import socket
import sys
import tempfile
from zipfile import ZipFile
from unittest.mock import patch
import httpx
import uvicorn

ROOT = Path(__file__).resolve().parents[1]
CORE = Path(os.environ["LNBITS_CORE_PATH"]).resolve()
CONFIG = json.loads((ROOT / "config.json").read_text())
EXT, VERSION = (CONFIG["id"], CONFIG["version"])
ZIP = ROOT / "dist" / f"{EXT}-{VERSION}.zip"
REGISTRY = "https://raw.githubusercontent.com/lnbits/lnbits-extensions-wasm/main/extensions-dev.json"
PUBLISHED = False
SOURCE = REGISTRY if PUBLISHED else "https://fixtures.invalid/extensions-dev.json"
ORIGINAL = None
ORIGINAL_MANIFEST = "https://fixtures.invalid/python.json"


def local_artifacts():
    """Only substitute external fixture bytes. The installer checks the digest."""
    from lnbits.core.models import extensions
    from wasmtime import Engine
    from wasmtime.component import Component

    with ZipFile(ZIP) as archive:
        engine = Engine()
        module = Component(engine, archive.read(f"{EXT}/" + CONFIG["wasm"]["module"]))
        exports = module.type.exports(engine)
        for export in CONFIG["wasm"]["exports"]:
            assert export["name"] in exports, export
    archive_url = f"https://fixtures.invalid/{ZIP.name}"
    details_url = "https://fixtures.invalid/config.json"
    release = dict(
        CONFIG,
        archive=archive_url,
        details_link=details_url,
        hash=hashlib.sha256(ZIP.read_bytes()).hexdigest(),
        repo=f"https://github.com/lnbits/{EXT}",
    )
    metadata = {SOURCE: {"extensions": [release]}, details_url: CONFIG}
    archives = {archive_url: ZIP}

    async def fetch(url, error_msg):
        return metadata[url]

    async def download(url, save_path):
        save_path.write_bytes(archives[url].read_bytes())

    extensions.extension_metadata_get = fetch
    extensions.download_url_async = download


async def grant(api, endpoint, wallet, limit):
    (
        await api.post(
            endpoint + "/permissions/background-payment",
            json={
                "wallet_id": wallet,
                "max_amount": limit,
                "destination_policy": "external_allowed",
            },
        )
    ).raise_for_status()


async def check_missing_reply(api, url, request, wallet, expected):
    """Hash-only success, or a failed debit, must never release the reservation."""
    from lnbits.core.crud.payments import get_payments_paginated

    async def altered(**kwargs):
        assert kwargs["outgoing"] and not kwargs["incoming"]
        assert kwargs["wallet_id"] == wallet
        page = await get_payments_paginated(**kwargs)
        assert page.data
        page.data = [p.model_copy(update=change) for p in page.data]
        return page

    for change in (
        {"amount": 2000},
        {"memo": "different attempt"},
        {"status": "failed"},
    ):
        with patch("lnbits.core.crud.payments.get_payments_paginated", altered):
            rejected = await api.post(url + "/manage", json=request)
            assert rejected.status_code == 400, rejected.text
            assert "Do not retry" in rejected.text, rejected.text
    result = await api.post(url + "/manage", json=request)
    assert result.raise_for_status().json()["status"] == expected
    assert (await api.post(url + "/manage", json=request)).status_code == 400


async def run_tests(base):
    manager = "/api/v1/extension"
    endpoint = f"{manager}/{EXT}"
    async with httpx.AsyncClient(base_url=base, timeout=90, trust_env=False) as api:
        password = secrets.token_hex(18)
        login = await api.put(
            "/api/v1/auth/first_install",
            json={
                "username": "extension_admin",
                "password": password,
                "password_repeat": password,
                "first_install_token": "",
            },
        )
        token = login.raise_for_status().json()["access_token"]
        api.headers["Authorization"] = f"Bearer {token}"
        releases = (await api.get(endpoint + "/releases")).raise_for_status().json()
        matches = [
            r
            for r in releases
            if r["version"] == VERSION and r["source_repo"] == SOURCE
        ]
        assert len(matches) == 1, releases
        release = matches[0]
        assert release["hash"] == hashlib.sha256(ZIP.read_bytes()).hexdigest()
        assert {p["id"] for p in release["permissions"]} == {
            p["id"] for p in CONFIG["permissions"]
        }
        response = await api.post(
            manager,
            json={
                "ext_id": EXT,
                "archive": release["archive"],
                "source_repo": SOURCE,
                "version": VERSION,
                "permissions": release["permissions"],
            },
        )
        if response.is_error:
            raise RuntimeError(
                f"Install failed ({response.status_code}) {response.text[:400]}"
            )
        for action in ("deactivate", "activate", "enable"):
            result = await api.put(f"{endpoint}/{action}")
            assert result.raise_for_status().json()["success"], action
        print("Verified installation, permissions and reactivation", EXT, flush=True)
        url = "/api/v1/ext/" + EXT
        wallet = (
            (await api.post("/api/v1/wallet", json={"name": "Test"}))
            .raise_for_status()
            .json()
        )

        async def call(method, route, payload=None):
            result = await api.request(method, url + route, json=payload)
            if result.is_error:
                raise RuntimeError(
                    f"{EXT} {route}: {result.status_code} {result.text[:300]}"
                )
            return result.json()

        async with httpx.AsyncClient(base_url=base, trust_env=False) as guest:
            assert (await guest.get(url + "/dashboard")).status_code in {401, 403}
            assert (
                await guest.post(url + "/manage", json={"action": "create"})
            ).status_code in {401, 403}
        board = await call("GET", "/dashboard")
        assert "entries" in board, board
        data = dict(
            action="create",
            title="Fixture",
            wallet=wallet["id"],
            origin=base,
            description="Test",
            amount=10,
            limit=20,
            tags="sample",
        )
        entry = await call("POST", "/manage", data)
        assert entry["active"], entry
        path = "/view/" + entry["id"]
        shown = await call("GET", path)
        assert (
            "wallet" not in shown and "secret" not in shown and ("k1" not in shown)
        ), shown

        def provider(request):
            assert request.url.host == "raw.githubusercontent.com"
            assert request.url.path.endswith("/extensions.json")
            return httpx.Response(
                200, json={"extensions": [{"id": "other"}, {"id": "other "}]}
            )

        def fake_http(**kwargs):
            return httpx.AsyncClient(transport=httpx.MockTransport(provider))

        mock = patch("lnbits.core.wasm_ext.client.http.SafeHttpClient", fake_http)
        mock.start()
        assert (await call("POST", "/manage", dict(action="sync", id=entry["id"])))[
            "tags"
        ] == ["other", "sample"]
        sale = await call(
            "POST",
            "/submit/" + entry["id"],
            dict(
                rating=500,
                tag="sample",
                comment="Good",
                name="buyer",
                email="a@example.org",
                sats=10,
            ),
        )
        assert sale["pr"], sale
        status = await call("GET", "/receipt/" + sale["id"])
        assert status["status"] == "pending", status
        payer = (
            (await api.post("/api/v1/wallet", json={"name": "Payer"}))
            .raise_for_status()
            .json()
        )
        (
            await api.put(
                "/users/api/v1/balance", json={"id": payer["id"], "amount": 5000}
            )
        ).raise_for_status()
        async with httpx.AsyncClient(
            base_url=base,
            headers={"X-Api-Key": payer["adminkey"]},
            trust_env=False,
            timeout=30,
        ) as buyer:
            (
                await buyer.post(
                    "/api/v1/payments", json={"out": True, "bolt11": sale["pr"]}
                )
            ).raise_for_status()
        for attempt in range(25):
            status = await call("GET", "/receipt/" + sale["id"])
            if status["status"] == "paid":
                break
            await asyncio.sleep(0.1)
        assert status["status"] == "paid", status
        assert status == await call("GET", "/receipt/" + sale["id"])
        print("Verified settlement and stable receipt", EXT, flush=True)
        assert (await call("GET", path))["average"] == 500
        await call(
            "POST", "/manage", dict(action="remove", id=entry["id"], order=sale["id"])
        )
        assert (await call("GET", path))["reviews"] == []
        await call(
            "POST",
            "/manage",
            {**data, "action": "edit", "id": entry["id"], "amount": 0},
        )
        assert (
            await call("POST", "/submit/" + entry["id"], dict(rating=800, tag="sample"))
        )["published"]
        mock.stop()
        manifest = await api.get("/ext-manifest/reviews/p/" + entry["id"])
        assert manifest.raise_for_status().json()["name"] == "Fixture"
        submit = "/submit/" + entry["id"]
        invalid = await api.post(url + submit, json=dict(rating=500, tag="unknown"))
        assert invalid.status_code == 400
        untrusted = await api.post(
            url + submit, json=dict(rating=500, tag="sample", comment="a" * 21)
        )
        assert untrusted.status_code == 400
        for name, rating in [("B", 250), ("A", 750)]:
            await call(
                "POST",
                submit,
                dict(name=name, comment="Example", tag="sample", rating=rating),
            )
        page = await call(
            "GET", path + "?tag=sample&sortby=name&direction=asc&limit=1&search=example"
        )
        assert (
            page["total"] == 2 and page["count"] == 3 and page["average"] == 600
        ), page
        assert page["reviews"][0]["name"] == "A" and "id" not in page["reviews"][0]
        page = await call(
            "GET",
            path
            + "?tag=sample&sortby=name&direction=asc&limit=1&search=example&offset=1",
        )
        assert page["reviews"][0]["name"] == "B"
        assert (await call("GET", path + "?tag=sample&name=A"))["total"] == 1
        print(
            "Verified filtering, sorting, pagination and global statistics", flush=True
        )

        from lnbits.core.services.payments import create_invoice, pay_invoice
        from types import SimpleNamespace

        await call(
            "POST",
            "/manage",
            {**data, "action": "edit", "id": entry["id"], "amount": 100},
        )
        await grant(api, endpoint, wallet["id"], 2)
        fee_wallet = (
            (await api.post("/api/v1/wallet", json={"name": "Test tribute"}))
            .raise_for_status()
            .json()
        )
        fee_bill = await create_invoice(
            wallet_id=fee_wallet["id"], amount=2, memo="Simulated tribute"
        )
        attempts = []

        async def fake_lnurl(data, wallet):
            assert str(data.lnurl) == "lnbits@nostr.com"
            attempts.append(data.amount)
            if len(attempts) == 1:
                raise ValueError("Simulated invoice lookup failure")
            return None, SimpleNamespace(pr=fee_bill.bolt11, successAction=None)

        with patch("lnbits.core.services.lnurl.fetch_lnurl_pay_request", fake_lnurl):
            order = await call("POST", submit, dict(rating=700, tag="sample"))
            await pay_invoice(wallet_id=payer["id"], payment_request=order["pr"])
            receipt = "/receipt/" + order["id"]
            for _ in range(40):
                await api.get(url + receipt)
                if attempts:
                    break
                await asyncio.sleep(0.1)
            assert attempts == [2000], attempts
            assert (await call("GET", receipt))["status"] == "paid"
            retry = dict(action="tribute", order=order["id"])
            assert (await call("POST", "/manage", retry))["checkReceipt"] == order["id"]
            assert (await call("GET", receipt))["status"] == "paid"
            assert (await call("GET", receipt))["status"] == "paid"
            assert attempts == [2000, 2000], attempts
            assert (await api.post(url + "/manage", json=retry)).status_code == 400
            board = await call("GET", "/dashboard")
            stored = next(o for o in board["orders"] if o["id"] == order["id"])
            assert stored["tribute"]["status"] == "paid", stored

            from lnbits.core.wasm_ext.api.models import PayInvoiceResponse

            fee_bill = await create_invoice(
                wallet_id=fee_wallet["id"], amount=2, memo="Lost tribute reply"
            )
            lost = await call("POST", submit, dict(rating=500, tag="sample"))
            receipt = "/receipt/" + lost["id"]

            def lost_reply(payment):
                assert payment.success and payment.payment_hash == fee_bill.payment_hash
                return PayInvoiceResponse(ok=False, error="Lost response")

            with patch(
                "lnbits.core.wasm_ext.api.host._pay_invoice_response", lost_reply
            ):
                await pay_invoice(wallet_id=payer["id"], payment_request=lost["pr"])
                for _ in range(40):
                    await api.get(url + receipt)
                    if len(attempts) == 3:
                        break
                    await asyncio.sleep(0.1)
            assert (await call("GET", receipt))["status"] == "paid"
            board = await call("GET", "/dashboard")
            stored = next(o for o in board["orders"] if o["id"] == lost["id"])
            assert stored["tribute"]["status"] == "reserved", stored
            await check_missing_reply(
                api, url, dict(action="tribute", order=lost["id"]), wallet["id"], "paid"
            )
            assert (await call("GET", receipt))["status"] == "paid"
            assert attempts == [2000, 2000, 2000], attempts
            print("Verified lost tribute reply against outgoing history", flush=True)
        await call(
            "POST",
            "/manage",
            {**data, "action": "edit", "id": entry["id"], "amount": 0},
        )
        print(
            "Verified developer tribute failure, manual recovery and duplicate protection",
            flush=True,
        )
        print("Verified owner and public routes", EXT, flush=True)
        browser = await asyncio.create_subprocess_exec(
            "node",
            "dev/browser.mjs",
            cwd=ROOT,
            env=dict(
                os.environ, BASE_URL=base, ADMIN_TOKEN=token, ENTRY_ID=entry["id"]
            ),
        )
        if await browser.wait():
            raise RuntimeError("Browser verification failed")


async def test_server(data):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
        base = f"http://127.0.0.1:{port}"
        os.environ.update(
            HOST="127.0.0.1",
            PORT=str(port),
            LNBITS_BASEURL=base,
            LNBITS_BACKEND_WALLET_CLASS="FakeWallet",
            LNBITS_ADMIN_UI="true",
            LNBITS_ALLOW_NEW_ACCOUNTS="true",
            LNBITS_DATA_FOLDER=data,
            LNBITS_DATABASE_URL="",
            LNBITS_EXTENSIONS_PATH=data,
            LNBITS_WASM_EXTENSIONS_PATH=f"{data}/wasm_extensions",
            LNBITS_EXTENSIONS_MANIFESTS=json.dumps(
                [ORIGINAL_MANIFEST] if ORIGINAL else []
            ),
            LNBITS_EXTENSIONS_DEFAULT_INSTALL="[]",
            LNBITS_WASM_EXTENSIONS_MANIFESTS=json.dumps([SOURCE]),
            AUTH_HTTPS_ONLY="false",
            DEBUG="false",
            LNBITS_ENABLE_LOG_TO_FILE="false",
        )
        os.chdir(CORE)
        sys.path.insert(0, str(CORE))
        from lnbits.app import create_app
        from lnbits.settings import settings

        assert Path(settings.lnbits_path).resolve() == CORE / "lnbits"
        assert settings.lnbits_backend_wallet_class == "FakeWallet"
        if not PUBLISHED:
            local_artifacts()
        from lnbits.core import tasks
        from lnbits.utils import exchange_rates

        async def test_price(currency):
            return 100000.0

        async def test_rates(currency):
            return [("fixture", 100000.0)]

        tasks.btc_price_from_aggregator = exchange_rates.btc_price_from_aggregator = (
            test_price
        )
        tasks.btc_rates = exchange_rates.btc_rates = test_rates
        server = uvicorn.Server(uvicorn.Config(create_app(), log_level="warning"))
        serving = asyncio.create_task(server.serve(sockets=[sock]))
        try:
            async with asyncio.timeout(90):
                while not server.started:
                    if serving.done():
                        raise RuntimeError("Core failed to start")
                    await asyncio.sleep(0.05)
            await run_tests(base)
        finally:
            server.should_exit = True
            await asyncio.wait_for(serving, 15)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as data:
        asyncio.run(test_server(data))
