-- Initial schema for Nemotron Update Server

CREATE TABLE IF NOT EXISTS releases (
    version TEXT PRIMARY KEY,
    channel TEXT NOT NULL,
    platform TEXT NOT NULL,
    arch TEXT NOT NULL,
    release_notes TEXT NOT NULL,
    published_at TEXT NOT NULL,
    signature TEXT NOT NULL,
    manifest_hash TEXT NOT NULL,
    assets_json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS assets (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    release_version TEXT NOT NULL REFERENCES releases(version),
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    size INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    url TEXT NOT NULL,
    delta_from TEXT
);

CREATE INDEX IF NOT EXISTS idx_releases_channel_platform_arch
ON releases(channel, platform, arch);

CREATE INDEX IF NOT EXISTS idx_assets_release_version
ON assets(release_version);