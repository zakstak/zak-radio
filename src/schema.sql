CREATE TABLE likes (
	track_id text primary key, liked integer not null default 0, updated_at real not null
, disliked integer not null default 0
	check(disliked between 0 and 9007199254740990));

CREATE TABLE reader_items (
	id text primary key, title text not null, source_url text, source_type text not null,
	source_hash text not null, author text, published_at text, uploaded_at real not null,
	generated_at real, status text not null default 'draft', voice text not null default 'saga_nb_readable',
	tts_backend text not null default 'kokoro', tts_speed real, storage_dir text not null,
	source_path text not null, normalized_text_path text not null, manifest_path text not null,
	total_duration real not null default 0, segment_count integer not null default 0,
	audio_bytes integer not null default 0, extractor_version text not null, quality_score real,
	quality_warnings text not null default '[]', cleanup_after real, notes text
);

CREATE TABLE reader_segments (
	id integer primary key autoincrement,
	item_id text not null references reader_items(id) on delete cascade,
	segment_index integer not null, heading_path text not null default '[]', kind text not null,
	text text not null, char_start integer not null, char_end integer not null, audio_path text,
	duration real not null default 0, audio_bytes integer not null default 0,
	status text not null default 'pending', audio_sha256 text not null default '', unique(item_id, segment_index)
);

CREATE TABLE app_metadata (
			key text primary key,
			value text not null
		);

CREATE TABLE "reader_playback" (
			item_id text primary key references reader_items(id) on delete cascade,
			segment_index integer not null default 0,
			position real not null default 0,
			playing integer not null default 0,
			updated_at real not null,
			revision integer not null default 0
				check(revision between 0 and 9007199254740990),
			writer_id text not null default '',
			writer_sequence integer not null default 0 check(writer_sequence >= 0)
		);

CREATE TABLE "skip_counts" (
			track_id text primary key,
			skip_count integer not null default 0
				check(skip_count between 0 and 9007199254740990)
		);

CREATE TABLE "stations" (
			id text primary key,
			kind text not null check(kind in ('shared', 'temporary')),
			owner_hash text not null default '', track_id text not null,
			position real not null default 0, playing integer not null default 0,
			repeat_one integer not null default 0, shuffle integer not null default 0,
			created_at real not null, updated_at real not null, track_changed_at real not null,
			expires_at real, revision integer not null default 1
				check(revision between 1 and 9007199254740990),
			creator_bucket text not null default '',
			check((id='main' and kind='shared' and owner_hash='' and creator_bucket='' and expires_at is null) or
			      (id<>'main' and kind='temporary' and length(owner_hash)=64
			       and owner_hash not glob '*[^0-9a-f]*' and length(creator_bucket)=64
			       and creator_bucket not glob '*[^0-9a-f]*' and expires_at is not null
			       and length(id) in (12,32) and id not glob '*[^0-9a-f]*'))
		);

CREATE INDEX stations_expiry on stations(expires_at) where expires_at is not null;

CREATE TRIGGER temporary_station_capacity before insert on stations
			when new.kind='temporary' and (
				(select count(*) from stations where kind='temporary') >= 100 or
				(select count(*) from stations
				 where kind='temporary' and creator_bucket=new.creator_bucket) >= 5
			)
			begin select raise(abort, 'temporary station capacity reached'); end;

CREATE TABLE station_creation_keys (
	key_hash text primary key
		check(length(key_hash)=64 and key_hash not glob '*[^0-9a-f]*'),
	station_id text not null unique references stations(id) on delete cascade,
	owner_hash text not null
		check(length(owner_hash)=64 and owner_hash not glob '*[^0-9a-f]*'),
	created_at real not null
);

CREATE TABLE station_queue (
	station_id text not null references stations(id) on delete cascade,
	position integer not null check(position between 0 and 99),
	track_id text not null,
	primary key(station_id, position)
);

CREATE TABLE station_definitions (
	station_id text primary key references stations(id) on delete cascade,
	name text not null check(length(name) between 1 and 80),
	source_type text not null check(source_type in ('filter', 'list')),
	filter_mode text not null default 'all'
		check(filter_mode in ('all', 'liked', 'covers', 'recent')),
	filter_query text not null default '' check(length(filter_query)<=160),
	random_mode text not null default 'deck'
		check(random_mode in ('true_random', 'deck')),
	skip_disliked integer not null default 0 check(skip_disliked in (0,1)),
	created_at real not null,
	updated_at real not null,
	check(source_type='filter' or (filter_mode='all' and filter_query=''))
);

CREATE TABLE station_tracks (
	station_id text not null references station_definitions(station_id) on delete cascade,
	position integer not null check(position between 0 and 4999),
	track_id text not null,
	primary key(station_id, position),
	unique(station_id, track_id)
);

CREATE TABLE station_rotation (
	station_id text not null references station_definitions(station_id) on delete cascade,
	position integer not null check(position between 0 and 4999),
	track_id text not null,
	primary key(station_id, position),
	unique(station_id, track_id)
);

CREATE TABLE song_upload_keys (
 id text primary key not null check(length(id)=32 and id not glob '*[^0-9a-f]*'),
 token_hash text not null unique check(length(token_hash)=64 and token_hash not glob '*[^0-9a-f]*'),
 owner_hash text not null check(length(owner_hash)=64 and owner_hash not glob '*[^0-9a-f]*'),
 name text not null check(length(name) between 1 and 80),
 created_at integer not null check(created_at>=0),
 expires_at integer not null check(expires_at>created_at)
 );
