# REST API

All `/v1/*` collection and media routes require `Authorization: Bearer <sync_key>` and enforce an **8 MiB** request body limit. `/health` and `/v1/auth/oidc*` are public.

## Conventions

- **Errors**: `{"error": {"code": "...", "message": "..."}}`
  - `400`: `invalid_json`, `invalid_path`, `invalid_query`
  - `401`: `unauthorized`, `oidc_login_failed`
  - `403`: `forbidden`
  - `404`: `not_found`
  - `409`: `duplicate_note`, `sync_in_progress`, `already_exists`
  - `422`: `invalid_input`
- **Sync concurrency**: REST requests during an active native sync return `409 sync_in_progress` (retry after sync completes; abandoned sessions expire after 5 minutes).

## Endpoints

| Method   | Route                        | Description                                        |
| -------- | ---------------------------- | -------------------------------------------------- |
| `GET`    | `/health`                    | Process liveness (`200 OK`)                        |
| `GET`    | `/v1/auth/oidc`              | Redirect to Pocket ID login (when OIDC is enabled) |
| `GET`    | `/v1/auth/oidc/callback`     | Exchange OIDC code and return account token        |
| `GET`    | `/v1/decks`                  | List regular decks                                 |
| `POST`   | `/v1/decks`                  | Create a deck                                      |
| `GET`    | `/v1/notetypes`              | List note types (ID, name, field names)            |
| `POST`   | `/v1/notetypes`              | Create a note type (`NotetypeSchema11`)            |
| `GET`    | `/v1/notetypes/{id}`         | Read a note type (`NotetypeSchema11`)              |
| `PUT`    | `/v1/notetypes/{id}`         | Replace a note type (`NotetypeSchema11`)           |
| `DELETE` | `/v1/notetypes/{id}`         | Delete a note type and its notes/cards             |
| `GET`    | `/v1/notes`                  | Search notes with Anki query syntax                |
| `POST`   | `/v1/notes`                  | Create a note and generate cards                   |
| `GET`    | `/v1/notes/{id}`             | Read a note's fields, tags, and card IDs           |
| `PATCH`  | `/v1/notes/{id}`             | Update supplied fields and/or tags                 |
| `DELETE` | `/v1/notes/{id}`             | Delete a note and its cards                        |
| `GET`    | `/v1/cards/{id}`             | Read card identity and scheduling metadata         |
| `POST`   | `/v1/media`                  | Upload raw media bytes                             |
| `GET`    | `/v1/media/files/{filename}` | Download a media file                              |
| `GET`    | `/v1/media/check`            | Report missing and unused media                    |

## Auth (OIDC)

### `GET /v1/auth/oidc`

Starts the PKCE login flow and redirects (`303 See Other`) to the configured OIDC provider with a 5-minute `HttpOnly`, `SameSite=Lax` cookie (`__Host-onedict_oidc` over HTTPS).

### `GET /v1/auth/oidc/callback?state=...&code=...`

Verifies the callback and returns a non-cacheable JSON response (`200 OK`):

```json
{
  "username": "alice",
  "token": "<sync_key>",
  "token_type": "Bearer"
}
```

## Decks

### `GET /v1/decks`

```json
{
  "decks": [
    {
      "id": 1,
      "name": "Default"
    }
  ]
}
```

### `POST /v1/decks`

Request:

```json
{
  "name": "OneDict::English"
}
```

Response (`201 Created`):

```json
{
  "id": 1700000000000
}
```

## Note types

Note type details use Anki's `NotetypeSchema11` JSON representation (`flds`, `tmpls`, `css`, `qfmt`, `afmt`, etc.).

### `GET /v1/notetypes`

```json
{
  "notetypes": [
    {
      "id": 1700000000001,
      "name": "Basic",
      "fields": ["Front", "Back"]
    }
  ]
}
```

### `GET /v1/notetypes/{id}`

Returns the full `NotetypeSchema11` object (`200 OK`).

### `POST /v1/notetypes`

Accepts a full `NotetypeSchema11` object (Anki assigns a new `id` regardless of the supplied one) and returns the created object (`201 Created`).

### `PUT /v1/notetypes/{id}`

Replaces the note type (`id` in body must match `{id}` in URL) and returns the updated object (`200 OK`).

- Preserve existing field/template `ord` values when renaming or reordering; use `null` for new entries.
- Omitted fields/templates are removed; structural changes require a full sync in native clients.

### `DELETE /v1/notetypes/{id}`

Deletes the note type along with its notes and cards (`204 No Content`).

## Notes

### `GET /v1/notes?q=&offset=0&limit=100`

Searches using Anki query syntax (`limit` must be `1..=1000`, default `100`):

```json
{
  "total": 1,
  "note_ids": [1700000000002]
}
```

### `POST /v1/notes`

Requires all fields defined by the note type. Duplicates on the first field return `409 duplicate_note` unless `allow_duplicate` is `true`.

Request:

```json
{
  "notetype_id": 1700000000001,
  "deck_id": 1,
  "fields": {
    "Front": "example",
    "Back": "definition [sound:word.mp3]"
  },
  "tags": ["OneDict"],
  "allow_duplicate": false
}
```

Response (`201 Created`):

```json
{
  "id": 1700000000002,
  "notetype_id": 1700000000001,
  "fields": {
    "Front": "example",
    "Back": "definition [sound:word.mp3]"
  },
  "tags": ["OneDict"],
  "card_ids": [1700000000003]
}
```

### `GET /v1/notes/{id}`

Returns the same note object (`200 OK`).

### `PATCH /v1/notes/{id}`

Updates only the supplied `fields` and replaces `tags` only if provided; omitting either preserves existing values.

Request:

```json
{
  "fields": {
    "Front": "updated"
  },
  "tags": ["OneDict"]
}
```

Response (`200 OK`): updated note object.

### `DELETE /v1/notes/{id}`

Response (`200 OK`):

```json
{
  "deleted": 1700000000002
}
```

## Cards

### `GET /v1/cards/{id}`

```json
{
  "id": 1700000000003,
  "note_id": 1700000000002,
  "deck_id": 1,
  "template_index": 0,
  "queue": 0,
  "due": 1,
  "interval": 0,
  "reps": 0,
  "lapses": 0
}
```

## Media

### `POST /v1/media?filename=word.mp3`

Uploads raw bytes in the request body (`filename` must be a non-empty basename). Always reference the returned `filename`, as Anki may normalize or rename on collision.

Response (`201 Created`):

```json
{
  "filename": "word.mp3"
}
```

### `GET /v1/media/files/{filename}`

Returns the raw file bytes (`200 OK`).

### `GET /v1/media/check`

```json
{
  "missing": ["missing.mp3"],
  "unused": ["old.mp3"],
  "missing_note_ids": [1700000000002]
}
```
