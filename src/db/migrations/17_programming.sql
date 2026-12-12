create table if not exists radio_rotation (
    position integer primary key check(position between 0 and 4999),
    track_id text not null unique
);
insert into app_metadata(key, value) values ('radio_random_mode', 'deck')
    on conflict(key) do nothing;
insert into app_metadata(key, value) values ('radio_skip_disliked', '0')
    on conflict(key) do nothing;
