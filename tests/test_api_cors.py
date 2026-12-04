"""The renderer must be able to call the API from the Tauri WebView."""

from backend.api.app import ALLOWED_ORIGINS, create_app


def test_tauri_origin_is_allowed() -> None:
    assert "http://tauri.localhost" in ALLOWED_ORIGINS


def test_vite_dev_server_is_allowed() -> None:
    assert "http://localhost:5173" in ALLOWED_ORIGINS


def test_cors_header_is_returned_for_the_tauri_origin() -> None:
    app = create_app({"TESTING": True})
    client = app.test_client()

    response = client.get("/api/jobs", headers={"Origin": "http://tauri.localhost"})

    assert response.headers.get("Access-Control-Allow-Origin") == "http://tauri.localhost"
