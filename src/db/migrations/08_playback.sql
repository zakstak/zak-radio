delete from reader_playback
 where not exists (
    select 1 from reader_items where reader_items.id=reader_playback.item_id
 );

create table reader_playback_v8 (
    item_id text primary key references reader_items(id) on delete cascade,
    segment_index integer not null default 0,
    position real not null default 0,
    playing integer not null default 0,
    updated_at real not null,
    revision integer not null default 0 check(revision >= 0),
    writer_id text not null default '',
    writer_sequence integer not null default 0 check(writer_sequence >= 0)
);

insert into reader_playback_v8
    (item_id, segment_index, position, playing, updated_at, revision)
 select item_id, segment_index, position, playing, updated_at, revision
 from reader_playback;

drop table reader_playback;

alter table reader_playback_v8 rename to reader_playback;
