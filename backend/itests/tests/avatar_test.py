import os
import struct
import time
import random
from datetime import datetime, timezone
import requests
import pytest

from _utils import DebugClient

BASE = "http://localhost:3742/api"
URL_GLOBAL = f"{BASE}/v1/global"
URL_STATIC = f"{BASE}/v1/static"

ASSETS_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
# Matches OBJECT_STORE_PATH=itests/temp/storage in backend/.env
# (backend runs from the backend/ directory, so path is relative to it)
STORAGE_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "temp", "storage")

ASSET_JPG = os.path.join(ASSETS_DIR, "photo_2025-09-13_00-46-10.jpg")
ASSET_WEBP = os.path.join(ASSETS_DIR, "audi_a5__622692711hd.webp")
# Find the PNG asset by extension rather than hardcoding its Cyrillic filename.
_png_candidates = [f for f in os.listdir(ASSETS_DIR) if f.lower().endswith(".png")]
ASSET_PNG = os.path.join(ASSETS_DIR, _png_candidates[0]) if _png_candidates else None


def auth_headers(token: str) -> dict:
    return {"Authorization": f"Bearer {token}"}


def json_auth_headers(token: str) -> dict:
    return {"Authorization": f"Bearer {token}", "Content-Type": "application/json"}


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


def _wait_for_static(path: str, timeout: float = 10.0) -> bool:
    """Poll the static endpoint until the file is available or timeout expires."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        resp = requests.get(f"{URL_STATIC}/{path}")
        if resp.status_code == 200:
            return True
        time.sleep(0.3)
    return False


def _cleanup_media(storage_subdir: str, ulid: str) -> None:
    """Remove processed WebP derivatives from local object store after a test."""
    for suffix in ("_hd.webp", "_thumb.webp"):
        path = os.path.join(STORAGE_DIR, storage_subdir, f"{ulid}{suffix}")
        try:
            os.remove(path)
        except FileNotFoundError:
            pass


def _cleanup_avatar(ulid: str) -> None:
    """Remove processed user avatar WebP files from local object store after a test."""
    _cleanup_media("user_avatars", ulid)


def _upload_avatar(user_id: str, token: str, asset_path: str = None) -> requests.Response:
    asset_path = asset_path or ASSET_JPG
    with open(asset_path, "rb") as f:
        return requests.post(
            f"{URL_GLOBAL}/users/{user_id}/upload/avatar",
            headers=auth_headers(token),
            files={"file": (os.path.basename(asset_path), f, "image/jpeg")},
        )


# ------------------- Fixtures --------------------


@pytest.fixture(scope="module")
def admin_token():
    resp = requests.post(f"{BASE}/v1/login", json={"user": "root", "password": "changeme"})
    assert resp.status_code == 200, f"Root login failed: {resp.text}"
    return resp.json()["token"]


@pytest.fixture(scope="module")
def debug(admin_token) -> DebugClient:
    return DebugClient(admin_token)


@pytest.fixture(scope="module")
def regular_user(admin_token):
    num = random.randint(100000, 999999)
    user = f"avatar_user_{num}"
    reg = requests.post(f"{BASE}/v1/register", json={"user": user, "password": user})
    assert reg.status_code in (201, 409), f"Register failed: {reg.text}"
    resp = requests.post(f"{BASE}/v1/login", json={"user": user, "password": user})
    assert resp.status_code == 200, f"Login failed: {resp.text}"
    uid = f"u_{user}"
    yield {"user_id": uid, "token": resp.json()["token"]}
    requests.delete(f"{URL_GLOBAL}/users/{uid}", headers=json_auth_headers(admin_token))


@pytest.fixture(scope="module")
def other_user(admin_token):
    num = random.randint(100000, 999999)
    user = f"avatar_other_{num}"
    reg = requests.post(f"{BASE}/v1/register", json={"user": user, "password": user})
    assert reg.status_code in (201, 409), f"Register failed: {reg.text}"
    resp = requests.post(f"{BASE}/v1/login", json={"user": user, "password": user})
    assert resp.status_code == 200, f"Login failed: {resp.text}"
    uid = f"u_{user}"
    yield {"user_id": uid, "token": resp.json()["token"]}
    requests.delete(f"{URL_GLOBAL}/users/{uid}", headers=json_auth_headers(admin_token))


@pytest.fixture(scope="module")
def test_group(admin_token, regular_user):
    gid = f"g_avatar_grp_{random.randint(100000, 999999)}"
    resp = requests.post(
        f"{URL_GLOBAL}/groups",
        headers=json_auth_headers(admin_token),
        json={
            "id": gid,
            "name": "Avatar Test Group",
            "acl": {
                "list": [
                    {"permissions": 127, "principals": [regular_user["user_id"]]},
                ],
                "last_mod_date": datetime.now(timezone.utc).isoformat(),
            },
        },
    )
    assert resp.status_code == 201, f"Group creation failed: {resp.text}"
    yield gid
    requests.delete(f"{URL_GLOBAL}/groups/{gid}", headers=json_auth_headers(admin_token))


@pytest.fixture(scope="module")
def test_service_account(admin_token, regular_user):
    sa_id = f"sa_avatar_sa_{random.randint(100000, 999999)}"
    resp = requests.post(
        f"{URL_GLOBAL}/service_accounts",
        headers=json_auth_headers(admin_token),
        json={
            "id": sa_id,
            "name": "Avatar Test Bot",
            "acl": {
                "list": [
                    {"permissions": 31, "principals": [regular_user["user_id"]]},
                ],
                "last_mod_date": datetime.now(timezone.utc).isoformat(),
            },
        },
    )
    assert resp.status_code == 201, f"ServiceAccount creation failed: {resp.text}"
    yield sa_id
    requests.delete(
        f"{URL_GLOBAL}/service_accounts/{sa_id}",
        headers=json_auth_headers(admin_token),
    )


# ------------------- Happy path: self-upload --------------------


def test_user_can_upload_own_avatar_jpg(regular_user):
    """User uploads a JPEG avatar for themselves; response contains a ulid."""
    resp = _upload_avatar(regular_user["user_id"], regular_user["token"])

    assert resp.status_code == 201, f"Expected 201, got {resp.status_code}: {resp.text}"
    data = resp.json()
    assert "ulid" in data, f"Response missing 'ulid': {data}"
    assert len(data["ulid"]) > 0

    _cleanup_avatar(data["ulid"])


def test_upload_immediately_sets_avatar_ulid_on_user(regular_user):
    """avatar_ulid is visible on the user document right after the upload response."""
    resp = _upload_avatar(regular_user["user_id"], regular_user["token"])
    assert resp.status_code == 201
    ulid = resp.json()["ulid"]

    user_resp = requests.get(
        f"{URL_GLOBAL}/users/{regular_user['user_id']}",
        headers=auth_headers(regular_user["token"]),
    )
    assert user_resp.status_code == 200
    assert user_resp.json().get("avatar_ulid") == ulid, (
        f"Expected avatar_ulid={ulid!r}, got {user_resp.json().get('avatar_ulid')!r}"
    )

    _cleanup_avatar(ulid)


def test_user_can_upload_own_avatar_png(regular_user):
    """User uploads a PNG; endpoint accepts it and returns a ulid."""
    if ASSET_PNG is None:
        pytest.skip("no PNG asset found in assets/")
    with open(ASSET_PNG, "rb") as f:
        resp = requests.post(
            f"{URL_GLOBAL}/users/{regular_user['user_id']}/upload/avatar",
            headers=auth_headers(regular_user["token"]),
            files={"file": ("screenshot.png", f, "image/png")},
        )

    assert resp.status_code == 201, f"Expected 201, got {resp.status_code}: {resp.text}"
    _cleanup_avatar(resp.json()["ulid"])


def test_inline_conversion_immediate_availability_and_webp_dimensions(regular_user, debug):
    """Inline libvips conversion makes WebP derivatives available immediately on 201 without polling."""
    resp = _upload_avatar(regular_user["user_id"], regular_user["token"])
    assert resp.status_code == 201, f"Upload failed: {resp.text}"
    ulid = resp.json()["ulid"]

    try:
        # Zero sleep/polling — derivatives must already exist in object store.
        hd_resp = requests.get(f"{URL_STATIC}/user_avatars/{ulid}_hd.webp")
        thumb_resp = requests.get(f"{URL_STATIC}/user_avatars/{ulid}_thumb.webp")
        assert hd_resp.status_code == 200, f"HD missing immediately after 201: {hd_resp.status_code}"
        assert thumb_resp.status_code == 200, f"Thumb missing immediately after 201: {thumb_resp.status_code}"

        assert parse_webp_dimensions(hd_resp.content) == (480, 480)
        assert parse_webp_dimensions(thumb_resp.content) == (128, 128)

        # Verify no unprocessed_images queue artifact was left behind and persistent_files is recorded.
        debug.assert_not_exists(
            "unprocessed_images",
            msg="Inline conversion should not leave unprocessed_images entries",
            _key=ulid,
        )
        pf = debug.assert_exists("persistent_files", _key=ulid)
        assert pf["format"] == "webp"
        assert pf["category"] == "user_avatars"
        assert pf["width"] == 480 and pf["height"] == 480
    finally:
        _cleanup_avatar(ulid)


# ------------------- Static file serving & ETag --------------------


def test_processed_avatar_served_after_background_conversion(regular_user):
    """HD and thumb WebP files appear on the static endpoint with WebP headers."""
    resp = _upload_avatar(regular_user["user_id"], regular_user["token"])
    assert resp.status_code == 201
    ulid = resp.json()["ulid"]

    try:
        hd_path = f"user_avatars/{ulid}_hd.webp"
        thumb_path = f"user_avatars/{ulid}_thumb.webp"

        assert _wait_for_static(hd_path), (
            f"HD avatar not available within 10 s: GET /v1/static/{hd_path}"
        )
        assert _wait_for_static(thumb_path), (
            f"Thumbnail not available within 10 s: GET /v1/static/{thumb_path}"
        )

        hd_resp = requests.get(f"{URL_STATIC}/{hd_path}")
        assert hd_resp.status_code == 200
        assert hd_resp.headers.get("Content-Type") == "image/webp"
        assert "public" in hd_resp.headers.get("Cache-Control", ""), (
            f"Expected Cache-Control: public, got: {hd_resp.headers.get('Cache-Control')}"
        )
        assert len(hd_resp.content) > 0, "HD file body is empty"
    finally:
        _cleanup_avatar(ulid)


def test_static_etag_and_if_none_match_304(regular_user):
    """Static endpoint returns strong ETag and honors If-None-Match (exact and weak), ignoring '*'."""
    resp = _upload_avatar(regular_user["user_id"], regular_user["token"])
    assert resp.status_code == 201
    ulid = resp.json()["ulid"]

    try:
        rel_path = f"user_avatars/{ulid}_hd.webp"
        url = f"{URL_STATIC}/{rel_path}"
        first = requests.get(url)
        assert first.status_code == 200
        etag = first.headers.get("ETag")
        assert etag == f'"{rel_path}"', f"Unexpected ETag: {etag!r}"

        # Strong If-None-Match -> 304 Not Modified with empty body
        cached = requests.get(url, headers={"If-None-Match": etag})
        assert cached.status_code == 304
        assert cached.content == b""
        assert cached.headers.get("ETag") == etag

        # Weak W/ If-None-Match (as sent by CDNs/proxies) -> 304 Not Modified
        weak_cached = requests.get(url, headers={"If-None-Match": f"W/{etag}"})
        assert weak_cached.status_code == 304
        assert weak_cached.content == b""

        # Bare '*' on a nonexistent ULID must NOT short-circuit to 304
        fake_url = f"{URL_STATIC}/user_avatars/01jz000000000000000000000_hd.webp"
        star_resp = requests.get(fake_url, headers={"If-None-Match": "*"})
        assert star_resp.status_code == 404
    finally:
        _cleanup_avatar(ulid)


def test_static_avatar_accessible_without_auth(regular_user):
    """Processed avatar files are served without a Bearer token."""
    resp = _upload_avatar(regular_user["user_id"], regular_user["token"])
    assert resp.status_code == 201
    ulid = resp.json()["ulid"]

    try:
        hd_path = f"user_avatars/{ulid}_hd.webp"
        # No Authorization header
        resp = requests.get(f"{URL_STATIC}/{hd_path}")
        assert resp.status_code == 200, (
            f"Expected 200 without auth, got {resp.status_code}: {resp.text}"
        )
    finally:
        _cleanup_avatar(ulid)


# ------------------- Group & Service Account media --------------------


def test_group_avatar_and_wallpaper_upload_and_acl(test_group, regular_user, other_user):
    """Group editor can upload group avatar + wallpaper; non-member gets 404."""
    avatar_ulid = None
    wallpaper_ulid = None
    try:
        with open(ASSET_JPG, "rb") as f:
            av_resp = requests.post(
                f"{URL_GLOBAL}/groups/{test_group}/upload/avatar",
                headers=auth_headers(regular_user["token"]),
                files={"file": ("group_av.jpg", f, "image/jpeg")},
            )
        assert av_resp.status_code == 201, f"Group avatar upload failed: {av_resp.text}"
        avatar_ulid = av_resp.json()["ulid"]

        with open(ASSET_WEBP, "rb") as f:
            wp_resp = requests.post(
                f"{URL_GLOBAL}/groups/{test_group}/upload/wallpaper",
                headers=auth_headers(regular_user["token"]),
                files={"file": ("group_wp.webp", f, "image/webp")},
            )
        assert wp_resp.status_code == 201, f"Group wallpaper upload failed: {wp_resp.text}"
        wallpaper_ulid = wp_resp.json()["ulid"]

        grp_doc = requests.get(
            f"{URL_GLOBAL}/groups/{test_group}",
            headers=auth_headers(regular_user["token"]),
        ).json()
        assert grp_doc.get("avatar_ulid") == avatar_ulid
        assert grp_doc.get("wallpaper_ulid") == wallpaper_ulid

        static_av = requests.get(f"{URL_STATIC}/group_avatars/{avatar_ulid}_hd.webp")
        assert static_av.status_code == 200
        assert parse_webp_dimensions(static_av.content) == (480, 480)

        static_wp = requests.get(f"{URL_STATIC}/group_wallpapers/{wallpaper_ulid}_hd.webp")
        assert static_wp.status_code == 200
        assert parse_webp_dimensions(static_wp.content) == (1400, 600)

        # Non-editor receives 404 (not 403)
        with open(ASSET_JPG, "rb") as f:
            denied = requests.post(
                f"{URL_GLOBAL}/groups/{test_group}/upload/avatar",
                headers=auth_headers(other_user["token"]),
                files={"file": ("group_av.jpg", f, "image/jpeg")},
            )
        assert denied.status_code == 404, f"Expected 404 for unauthorized group upload, got {denied.status_code}"
    finally:
        if avatar_ulid:
            _cleanup_media("group_avatars", avatar_ulid)
        if wallpaper_ulid:
            _cleanup_media("group_wallpapers", wallpaper_ulid)


def test_service_account_avatar_upload_and_principal_cache_invalidation(
    test_service_account, regular_user, other_user
):
    """Uploading a service_account avatar invalidates /v1/principals/resolve cache immediately."""
    ulid = None
    try:
        # Warm the principal_info cache before uploading an avatar.
        warm = requests.post(
            f"{BASE}/v1/principals/resolve",
            headers=json_auth_headers(regular_user["token"]),
            json={"ids": [test_service_account]},
        )
        assert warm.status_code == 200, warm.text
        assert warm.json()[test_service_account].get("avatar_ulid") is None

        with open(ASSET_JPG, "rb") as f:
            up = requests.post(
                f"{URL_GLOBAL}/service_accounts/{test_service_account}/upload/avatar",
                headers=auth_headers(regular_user["token"]),
                files={"file": ("bot.jpg", f, "image/jpeg")},
            )
        assert up.status_code == 201, f"SA avatar upload failed: {up.text}"
        ulid = up.json()["ulid"]

        # Without ?no-cache=true, resolved info must immediately reflect the new avatar_ulid.
        resolved = requests.post(
            f"{BASE}/v1/principals/resolve",
            headers=json_auth_headers(regular_user["token"]),
            json={"ids": [test_service_account]},
        )
        assert resolved.status_code == 200
        assert resolved.json()[test_service_account].get("avatar_ulid") == ulid

        thumb = requests.get(f"{URL_STATIC}/service_account_avatars/{ulid}_thumb.webp")
        assert thumb.status_code == 200
        assert parse_webp_dimensions(thumb.content) == (128, 128)

        # Unauthorized user gets 404
        with open(ASSET_JPG, "rb") as f:
            denied = requests.post(
                f"{URL_GLOBAL}/service_accounts/{test_service_account}/upload/avatar",
                headers=auth_headers(other_user["token"]),
                files={"file": ("bot.jpg", f, "image/jpeg")},
            )
        assert denied.status_code == 404
    finally:
        if ulid:
            _cleanup_media("service_account_avatars", ulid)


# ------------------- Admin upload --------------------


def test_admin_can_upload_avatar_for_another_user(admin_token, regular_user):
    """Root (ADM_GODMODE) can upload an avatar on behalf of any user."""
    resp = _upload_avatar(regular_user["user_id"], admin_token)
    assert resp.status_code == 201, f"Expected 201, got {resp.status_code}: {resp.text}"
    _cleanup_avatar(resp.json()["ulid"])


# ------------------- Access control --------------------


def test_other_user_cannot_upload_avatar_for_target(regular_user, other_user):
    """A regular user cannot upload an avatar for a different user; gets 404."""
    resp = _upload_avatar(regular_user["user_id"], other_user["token"])
    assert resp.status_code == 404, (
        f"Expected 404 (ACL denied), got {resp.status_code}: {resp.text}"
    )


def test_unauthenticated_upload_rejected(regular_user):
    """Upload without a Bearer token returns 401."""
    with open(ASSET_JPG, "rb") as f:
        resp = requests.post(
            f"{URL_GLOBAL}/users/{regular_user['user_id']}/upload/avatar",
            files={"file": ("photo.jpg", f, "image/jpeg")},
        )
    assert resp.status_code == 401, f"Expected 401, got {resp.status_code}: {resp.text}"


# ------------------- Input validation --------------------


def test_invalid_upload_type_rejected(regular_user):
    """An unknown upload_type returns 400."""
    with open(ASSET_JPG, "rb") as f:
        resp = requests.post(
            f"{URL_GLOBAL}/users/{regular_user['user_id']}/upload/banner",
            headers=auth_headers(regular_user["token"]),
            files={"file": ("photo.jpg", f, "image/jpeg")},
        )
    assert resp.status_code == 400, f"Expected 400, got {resp.status_code}: {resp.text}"


def test_missing_file_field_rejected(regular_user):
    """Multipart body without a 'file' field returns 400."""
    resp = requests.post(
        f"{URL_GLOBAL}/users/{regular_user['user_id']}/upload/avatar",
        headers=auth_headers(regular_user["token"]),
        files={"other_field": ("photo.jpg", b"some bytes", "image/jpeg")},
    )
    assert resp.status_code == 400, f"Expected 400, got {resp.status_code}: {resp.text}"


def test_non_image_bytes_rejected(regular_user):
    """Uploading a file whose bytes are not a valid image format returns 400."""
    resp = requests.post(
        f"{URL_GLOBAL}/users/{regular_user['user_id']}/upload/avatar",
        headers=auth_headers(regular_user["token"]),
        files={"file": ("data.bin", b"this is not an image", "application/octet-stream")},
    )
    assert resp.status_code == 400, f"Expected 400, got {resp.status_code}: {resp.text}"


def test_oversized_dimensions_header_rejected(regular_user):
    """Header-only preflight rejects decompression bombs (>8192 px edge) before decoding."""
    bomb_png = (
        b"\x89PNG\r\n\x1a\n"
        + struct.pack(">I4sIIBBBBB", 13, b"IHDR", 9000, 100, 8, 2, 0, 0, 0)
        + b"\x00\x00\x00\x00"
    )
    resp = requests.post(
        f"{URL_GLOBAL}/users/{regular_user['user_id']}/upload/avatar",
        headers=auth_headers(regular_user["token"]),
        files={"file": ("bomb.png", bomb_png, "image/png")},
    )
    assert resp.status_code == 400, f"Expected 400 for oversized image header, got {resp.status_code}: {resp.text}"


def test_upload_for_nonexistent_user_returns_404(admin_token):
    """Uploading for a user ID that does not exist returns 404."""
    with open(ASSET_JPG, "rb") as f:
        resp = requests.post(
            f"{URL_GLOBAL}/users/u_no_such_user_xyzzy/upload/avatar",
            headers=auth_headers(admin_token),
            files={"file": ("photo.jpg", f, "image/jpeg")},
        )
    assert resp.status_code == 404, f"Expected 404, got {resp.status_code}: {resp.text}"


# ------------------- Static file security --------------------


def test_static_rejects_paths_outside_allowed_dirs():
    """Paths not under allowed principal media directories return 404."""
    for bad_path in (
        "raw_uploads/something.jpg",
        "project_images/proj/01jz000000000000000000000_small.webp",
        "user_avatars/01jz000000000000000000000_hd.jpg",
        "etc/passwd",
        "secrets",
    ):
        resp = requests.get(f"{URL_STATIC}/{bad_path}")
        assert resp.status_code == 404, (
            f"Expected 404 for path {bad_path!r}, got {resp.status_code}"
        )


def test_static_rejects_path_traversal():
    """Paths containing '..' return 404."""
    for traversal in (
        "user_avatars/../raw_uploads/file.jpg",
        "user_avatars/../../etc/passwd",
    ):
        resp = requests.get(f"{URL_STATIC}/{traversal}")
        assert resp.status_code == 404, (
            f"Expected 404 for traversal {traversal!r}, got {resp.status_code}"
        )


def test_static_returns_404_for_nonexistent_avatar():
    """A well-formed path to a ULID that was never uploaded returns 404."""
    fake_path = "user_avatars/01jz000000000000000000000_hd.webp"
    resp = requests.get(f"{URL_STATIC}/{fake_path}")
    assert resp.status_code == 404, f"Expected 404, got {resp.status_code}: {resp.text}"
