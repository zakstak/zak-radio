create table if not exists likes (
    track_id text primary key, liked integer not null default 0, updated_at real not null
);
create table if not exists skips (
    id integer primary key autoincrement, track_id text not null, skipped_at real not null, elapsed real not null
);
create table if not exists reader_items (
    id text primary key, title text not null, source_url text, source_type text not null,
    source_hash text not null, author text, published_at text, uploaded_at real not null,
    generated_at real, status text not null default 'draft', voice text not null default 'saga_nb_readable',
    tts_backend text not null default 'kokoro', tts_speed real, storage_dir text not null,
    source_path text not null, normalized_text_path text not null, manifest_path text not null,
    total_duration real not null default 0, segment_count integer not null default 0,
    audio_bytes integer not null default 0, extractor_version text not null, quality_score real,
    quality_warnings text not null default '[]', cleanup_after real, notes text
);
create table if not exists reader_segments (
    id integer primary key autoincrement,
    item_id text not null references reader_items(id) on delete cascade,
    segment_index integer not null, heading_path text not null default '[]', kind text not null,
    text text not null, char_start integer not null, char_end integer not null, audio_path text,
    duration real not null default 0, audio_bytes integer not null default 0,
    status text not null default 'pending', unique(item_id, segment_index)
);
create table if not exists reader_playback (
    item_id text primary key references reader_items(id) on delete cascade,
    segment_index integer not null default 0, position real not null default 0,
    playing integer not null default 0, updated_at real not null
);
