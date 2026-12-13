drop trigger if exists temporary_station_capacity;

create table reader_playback_v12 (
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

insert into reader_playback_v12
    (item_id, segment_index, position, playing, updated_at, revision,
     writer_id, writer_sequence)
 select item_id, segment_index, position, playing, updated_at,
        case when revision between 0 and 9007199254740990 then revision else 0 end,
        writer_id, writer_sequence
 from reader_playback;

drop table reader_playback;

alter table reader_playback_v12 rename to reader_playback;

create table skip_counts_v12 (
    track_id text primary key,
    skip_count integer not null default 0
        check(skip_count between 0 and 9007199254740990)
);

insert into skip_counts_v12(track_id, skip_count)
 select track_id,
        case when skip_count between 0 and 9007199254740990 then skip_count else 0 end
 from skip_counts;

drop table skip_counts;

alter table skip_counts_v12 rename to skip_counts;

create table stations_v12 (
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

insert into stations_v12
    (id, kind, owner_hash, track_id, position, playing, repeat_one, shuffle,
     created_at, updated_at, track_changed_at, expires_at, revision, creator_bucket)
 select id, kind, owner_hash, track_id, position, playing, repeat_one, shuffle,
        created_at, updated_at, track_changed_at, expires_at,
        case when revision between 1 and 9007199254740990 then revision else 1 end,
        creator_bucket
 from stations;

drop table stations;

alter table stations_v12 rename to stations;
