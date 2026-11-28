"""Integration tests for project-scoped WebP image attachments (/v1/projects/{project}/images)."""

import os
import struct
from uuid import uuid4

import pytest
import requests

from _utils import (
    BASE,
    URL_GLOBAL,
    URL_LOGIN,
    URL_REGISTER,
    DebugClient,
    auth_headers,
    url_project,
    url_scoped,
)

ASSETS_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
STORAGE_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "temp", "storage")

ASSET_JPG = os.path.join(ASSETS_DIR, "photo_2025-09-13_00-46-10.jpg")
_png_candidates = [f for f in os.listdir(ASSETS_DIR) if f.lower().endswith(".png")]
ASSET_PNG = os.path.join(ASSETS_DIR, _png_candidates[0]) if _png_candidates else None


def bearer_only(token: str) -> dict:
    """Authorization header without Content-Type so requests sets multipart boundary."""
    return {"Authorization": f"Bearer {token}"}


def parse_webp_dimensions(data: bytes) -> tuple[int, int]:
    """Parse (width, height) from a RIFF WEBP byte buffer (VP8 / VP8L / VP8X)."""
    assert len(data) >= 30, f"WebP buffer too short ({len(data)} bytes)"
    assert data[:4] == b"RIFF" and data[8:12] == b"WEBP", (
        f"Not a RIFF WEBP header: {data[:16]!r}"
    )
    chunk_type = data[12:16]
    if chunk_type == b"VP8X":
        w = (data[24] | (data[25] << 8) | (data[26] << 16)) + 1
        h = (data[27] | (data[28] << 8) | (data[29] << 16)) + 1
        return w, h
    if chunk_type == b"VP8 ":
        assert data[23:26] == b"\x9d\x01\x2a", "Missing VP8 lossy sync code"
        raw_w, raw_h = struct.unpack_from("<HH", data, 26)
        return raw_w & 0x3FFF, raw_h & 0x3FFF
    if chunk_type == b"VP8L":
        assert data[20] == 0x2F, "Missing VP8L signature byte"
        bits = struct.unpack_from("<I", data, 21)[0]
        return (bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1
    raise AssertionError(f"Unsupported WebP first chunk: {chunk_type!r}")


def _upload_image(
    project_id: str,
    token: str,
    asset_path: str = ASSET_JPG,
    filename: str | None = None,
    mime: str = "image/jpeg",
) -> requests.Response:
    fname = filename or os.path.basename(asset_path)
    with open(asset_path, "rb") as f:
        return requests.post(
            url_scoped(project_id, "images"),
            headers=bearer_only(token),
            files={"file": (fname, f, mime)},
        )


# ------------------- Fixtures --------------------


@pytest.fixture(scope="module")
def image_env():
    """Set up root, editor, reader, create-only, and outsider users plus test projects."""
    root_login = requests.post(URL_LOGIN, json={"user": "root", "password": "changeme"})
    assert root_login.status_code == 200, root_login.text
    root_token = root_login.json()["token"]
    root_json = auth_headers(root_token)
    debug = DebugClient(root_token)

    users = {}
    for role in ("editor", "reader", "creator", "outsider"):
        uname = f"pimg_{role}_{uuid4().hex[:8]}"
        creds = {"user": uname, "password": f"{uname}_pw"}
        reg = requests.post(URL_REGISTER, json=creds)
        assert reg.status_code in (201, 409), reg.text
        lg = requests.post(URL_LOGIN, json=creds)
        assert lg.status_code == 200, lg.text
        users[role] = {"id": f"u_{uname}", "token": lg.json()["token"]}

    proj_main = f"pimg_main_{uuid4().hex[:8]}"
    proj_tickets_only = f"pimg_tix_{uuid4().hex[:8]}"
    proj_other = f"pimg_other_{uuid4().hex[:8]}"
    projects = [proj_main, proj_tickets_only, proj_other]

    try:
        # proj_main: editor=WRITE(31) unscoped, reader=READ(7) scoped to "images",
        # creator=CREATE(8) scoped to "images", outsider=no entry.
        r1 = requests.post(
            f"{URL_GLOBAL}/projects",
            headers=root_json,
            json={
                "id": proj_main,
                "name": "Project Images Main",
                "acl": {
                    "list": [
                        {"permissions": 31, "principals": [users["editor"]["id"]]},
                        {
                            "scope": "images",
                            "permissions": 7,
                            "principals": [users["reader"]["id"]],
                        },
                        {
                            "scope": "images",
                            "permissions": 8,
                            "principals": [users["creator"]["id"]],
                        },
                    ]
                },
            },
        )
        assert r1.status_code == 201, r1.text

        # proj_tickets_only: editor only has WRITE on scope="tickets" (must NOT grant images access).
        r2 = requests.post(
            f"{URL_GLOBAL}/projects",
            headers=root_json,
            json={
                "id": proj_tickets_only,
                "name": "Tickets Scope Only",
                "acl": {
                    "list": [
                        {
                            "scope": "tickets",
                            "permissions": 31,
                            "principals": [users["editor"]["id"]],
                        },
                    ]
                },
            },
        )
        assert r2.status_code == 201, r2.text

        # proj_other: separate project where editor ALSO has WRITE, to verify cross-project ULID isolation.
        r3 = requests.post(
            f"{URL_GLOBAL}/projects",
            headers=root_json,
            json={
                "id": proj_other,
                "name": "Other Project",
                "acl": {
                    "list": [
                        {"permissions": 31, "principals": [users["editor"]["id"]]},
                    ]
                },
            },
        )
        assert r3.status_code == 201, r3.text

        yield {
            "root_token": root_token,
            "debug": debug,
            "users": users,
            "proj_main": proj_main,
            "proj_tickets_only": proj_tickets_only,
            "proj_other": proj_other,
        }
    finally:
        for proj in projects:
            items = (
                requests.get(url_scoped(proj, "images"), headers=root_json)
                .json()
                .get("items", [])
            )
            for item in items:
                requests.delete(url_scoped(proj, "images", item["id"]), headers=root_json)
            proj_dir = os.path.join(STORAGE_DIR, "project_images", proj)
            if os.path.isdir(proj_dir):
                for fname in os.listdir(proj_dir):
                    try:
                        os.remove(os.path.join(proj_dir, fname))
                    except FileNotFoundError:
                        pass
                try:
                    os.rmdir(proj_dir)
                except OSError:
                    pass
            requests.delete(url_project(proj), headers=root_json)

        for u in users.values():
            requests.delete(f"{URL_GLOBAL}/users/{u['id']}", headers=root_json)


# ------------------- Upload, Metadata & Variants --------------------


def test_upload_jpeg_and_png_metadata_and_variants(image_env):
    """Upload generates 4 lossy WebP derivatives, records persistent_files, and streams all sizes."""
    proj = image_env["proj_main"]
    editor = image_env["users"]["editor"]
    reader = image_env["users"]["reader"]
    debug: DebugClient = image_env["debug"]

    created = _upload_image(proj, editor["token"], ASSET_JPG, filename="diagram.jpg")
    assert created.status_code == 201, created.text
    meta = created.json()

    ulid = meta["id"]
    assert meta["ulid"] == ulid
    assert meta["category"] == "project_images"
    assert meta["relation_type"] == "project"
    assert meta["owner"] == editor["id"]
    assert meta["project"] == proj
    assert meta["original_filename"] == "diagram.jpg"
    assert meta["format"] == "webp"
    assert meta["sizes"] == ["large", "preview", "small", "thumb"]
    assert meta["total_size_bytes"] > 0
    assert meta["width"] == 1280 and meta["height"] == 959
    assert meta["url"] == f"/api/v1/projects/{proj}/images/{ulid}"
    assert "filenames" not in meta, "Internal storage paths must be stripped from API response"
    assert meta["uri"] == {
        "hd": f"{ulid}_scaled.webp",
        "thumb": f"{ulid}_thumb.webp",
        "preview": f"{ulid}_preview.webp",
        "small": f"{ulid}_small.webp",
    }

    # Raw DB document must exist and carry the 4 object-store filenames.
    raw = debug.assert_exists("persistent_files", _key=ulid)
    assert len(raw["filenames"]) == 4

    # Default size (omitted ?size=) serves 'small' (longest edge <= 400 px).
    default_resp = requests.get(
        url_scoped(proj, "images", ulid),
        headers=bearer_only(reader["token"]),
    )
    assert default_resp.status_code == 200, default_resp.text
    assert default_resp.headers.get("Content-Type") == "image/webp"
    assert default_resp.headers.get("Cache-Control") == "private, max-age=86400"
    assert "Authorization" in default_resp.headers.get("Vary", "")
    w_small, h_small = parse_webp_dimensions(default_resp.content)
    assert max(w_small, h_small) == 400 and h_small < w_small

    # Explicit ?size=preview (width <= 800 px)
    prev_resp = requests.get(
        url_scoped(proj, "images", ulid),
        params={"size": "preview"},
        headers=bearer_only(reader["token"]),
    )
    assert prev_resp.status_code == 200
    w_prev, h_prev = parse_webp_dimensions(prev_resp.content)
    assert w_prev == 800 and h_prev < 800

    # Explicit ?size=large (1280x959 <= 2048 so never upscaled)
    large_resp = requests.get(
        url_scoped(proj, "images", ulid),
        params={"size": "large"},
        headers=bearer_only(reader["token"]),
    )
    assert large_resp.status_code == 200
    assert parse_webp_dimensions(large_resp.content) == (1280, 959)

    # Explicit ?size=thumb (exact 256x256 center-cropped square)
    thumb_resp = requests.get(
        url_scoped(proj, "images", ulid),
        params={"size": "thumb"},
        headers=bearer_only(reader["token"]),
    )
    assert thumb_resp.status_code == 200
    assert parse_webp_dimensions(thumb_resp.content) == (256, 256)

    # Browser <img src=...> authentication via `token` cookie (no Authorization header)
    cookie_resp = requests.get(
        url_scoped(proj, "images", ulid),
        params={"size": "thumb"},
        cookies={"token": reader["token"]},
    )
    assert cookie_resp.status_code == 200
    assert cookie_resp.content == thumb_resp.content

    # Unknown size query value -> 400 Bad Request
    bad_size = requests.get(
        url_scoped(proj, "images", ulid),
        params={"size": "gigantic"},
        headers=bearer_only(reader["token"]),
    )
    assert bad_size.status_code == 400

    # PNG upload also succeeds if asset is present
    if ASSET_PNG is not None:
        png_up = _upload_image(
            proj, editor["token"], ASSET_PNG, filename="screen.png", mime="image/png"
        )
        assert png_up.status_code == 201, png_up.text
        requests.delete(
            url_scoped(proj, "images", png_up.json()["id"]),
            headers=bearer_only(editor["token"]),
        )


# ------------------- Conditional ETag / 304 & Security --------------------


def test_etag_conditional_304_still_enforces_acl(image_env):
    """If-None-Match returns 304 for authorized readers, but unauthorized callers still get 404."""
    proj = image_env["proj_main"]
    editor = image_env["users"]["editor"]
    reader = image_env["users"]["reader"]
    outsider = image_env["users"]["outsider"]

    up = _upload_image(proj, editor["token"])
    assert up.status_code == 201
    ulid = up.json()["id"]

    try:
        img_url = url_scoped(proj, "images", ulid)
        first = requests.get(img_url, params={"size": "preview"}, headers=bearer_only(reader["token"]))
        assert first.status_code == 200
        etag = first.headers.get("ETag")
        assert etag == f'"{ulid}_preview.webp"'

        # Authorized conditional GET -> 304 (strong + weak ETag)
        for header_val in (etag, f"W/{etag}"):
            cached = requests.get(
                img_url,
                params={"size": "preview"},
                headers={**bearer_only(reader["token"]), "If-None-Match": header_val},
            )
            assert cached.status_code == 304
            assert cached.content == b""
            assert cached.headers.get("Cache-Control") == "private, max-age=86400"

        # Different size has a different ETag -> 200 OK
        diff_size = requests.get(
            img_url,
            params={"size": "thumb"},
            headers={**bearer_only(reader["token"]), "If-None-Match": etag},
        )
        assert diff_size.status_code == 200

        # Outsider presenting the exact valid ETag must STILL receive 404 (ACL runs before 304).
        leaked = requests.get(
            img_url,
            params={"size": "preview"},
            headers={**bearer_only(outsider["token"]), "If-None-Match": etag},
        )
        assert leaked.status_code == 404
    finally:
        requests.delete(url_scoped(proj, "images", ulid), headers=bearer_only(editor["token"]))


# ------------------- List & Cursor Pagination --------------------


def test_list_and_cursor_pagination(image_env):
    """GET /v1/projects/{project}/images supports unpaginated and cursor-paginated listing."""
    proj = image_env["proj_other"]
    editor = image_env["users"]["editor"]

    created_ids = []
    try:
        for idx in range(3):
            resp = _upload_image(proj, editor["token"], filename=f"page_{idx}.jpg")
            assert resp.status_code == 201, resp.text
            created_ids.append(resp.json()["id"])

        # Unpaginated list
        all_resp = requests.get(url_scoped(proj, "images"), headers=auth_headers(editor["token"]))
        assert all_resp.status_code == 200
        body = all_resp.json()
        assert "has_more" not in body and "next_cursor" not in body
        listed_ids = [item["id"] for item in body["items"]]
        assert listed_ids == sorted(created_ids)

        # Cursor-paginated traversal with limit=1
        collected = []
        cursor = None
        while True:
            params = {"limit": 1}
            if cursor:
                params["cursor"] = cursor
            page = requests.get(
                url_scoped(proj, "images"),
                params=params,
                headers=auth_headers(editor["token"]),
            )
            assert page.status_code == 200
            pdata = page.json()
            collected.extend(item["id"] for item in pdata["items"])
            if not pdata["has_more"]:
                assert "next_cursor" not in pdata
                break
            cursor = pdata["next_cursor"]

        assert collected == sorted(created_ids)
    finally:
        for img_id in created_ids:
            requests.delete(url_scoped(proj, "images", img_id), headers=bearer_only(editor["token"]))


# ------------------- ACL Matrix, Cross-Project Isolation & Deletion --------------------


def test_acl_matrix_cross_project_isolation_and_delete(image_env):
    """Verify scoped ACLs (READ vs CREATE vs MODIFY vs wrong scope), cross-project isolation, and DELETE cleanup."""
    proj_main = image_env["proj_main"]
    proj_tix = image_env["proj_tickets_only"]
    proj_other = image_env["proj_other"]
    root_token = image_env["root_token"]
    debug: DebugClient = image_env["debug"]
    editor = image_env["users"]["editor"]
    reader = image_env["users"]["reader"]
    creator = image_env["users"]["creator"]
    outsider = image_env["users"]["outsider"]

    # 1. Reader (READ=7 on scope="images") cannot upload (404).
    assert _upload_image(proj_main, reader["token"]).status_code == 404

    # 2. Outsider cannot upload or list (404).
    assert _upload_image(proj_main, outsider["token"]).status_code == 404
    assert (
        requests.get(url_scoped(proj_main, "images"), headers=auth_headers(outsider["token"])).status_code
        == 404
    )

    # 3. Wrong scope (editor has WRITE=31 on scope="tickets" in proj_tix) -> 404 on upload & list.
    assert _upload_image(proj_tix, editor["token"]).status_code == 404
    assert (
        requests.get(url_scoped(proj_tix, "images"), headers=auth_headers(editor["token"])).status_code
        == 404
    )

    # 4. Creator (CREATE=8 on scope="images") CAN upload (201), but CANNOT delete (404).
    up = _upload_image(proj_main, creator["token"], filename="from_creator.jpg")
    assert up.status_code == 201, up.text
    ulid = up.json()["id"]

    assert (
        requests.delete(
            url_scoped(proj_main, "images", ulid),
            headers=bearer_only(creator["token"]),
        ).status_code
        == 404
    )
    assert (
        requests.delete(
            url_scoped(proj_main, "images", ulid),
            headers=bearer_only(reader["token"]),
        ).status_code
        == 404
    )

    # 5. Cross-project isolation: editor has WRITE on BOTH proj_main and proj_other,
    #    but requesting proj_main's ULID via proj_other's route must return 404.
    assert (
        requests.get(
            url_scoped(proj_other, "images", ulid),
            headers=bearer_only(editor["token"]),
        ).status_code
        == 404
    )
    assert (
        requests.delete(
            url_scoped(proj_other, "images", ulid),
            headers=bearer_only(editor["token"]),
        ).status_code
        == 404
    )

    # 6. ADM_GODMODE (root) bypasses ACL on proj_tix (upload + serve + delete).
    root_up = _upload_image(proj_tix, root_token, filename="root_bypass.jpg")
    assert root_up.status_code == 201, root_up.text
    root_ulid = root_up.json()["id"]
    assert (
        requests.get(
            url_scoped(proj_tix, "images", root_ulid),
            headers=bearer_only(root_token),
        ).status_code
        == 200
    )
    assert (
        requests.delete(
            url_scoped(proj_tix, "images", root_ulid),
            headers=bearer_only(root_token),
        ).status_code
        == 204
    )

    # 7. Editor with MODIFY deletes ulid from proj_main -> 204, DB record + all 4 files removed.
    del_resp = requests.delete(
        url_scoped(proj_main, "images", ulid),
        headers=bearer_only(editor["token"]),
    )
    assert del_resp.status_code == 204, del_resp.text

    debug.assert_not_exists("persistent_files", _key=ulid)
    for suffix in ("_scaled.webp", "_preview.webp", "_small.webp", "_thumb.webp"):
        disk_path = os.path.join(STORAGE_DIR, "project_images", proj_main, f"{ulid}{suffix}")
        assert not os.path.exists(disk_path), f"Expected derivative removed from disk: {disk_path}"

    assert (
        requests.get(
            url_scoped(proj_main, "images", ulid),
            headers=bearer_only(editor["token"]),
        ).status_code
        == 404
    )
