select
    exists(select 1 from station_definitions where
        typeof(station_id) <> 'text' or length(cast(station_id as blob)) > 64 or
        instr(station_id,char(0)) > 0 or
        typeof(name) <> 'text' or length(cast(name as blob)) < 1 or
        length(cast(name as blob)) > 80 or instr(name,char(0)) > 0 or
        typeof(source_type) <> 'text' or source_type not in ('filter','list') or
        typeof(filter_mode) <> 'text' or filter_mode not in ('all','liked','covers','recent') or
        typeof(filter_query) <> 'text' or length(cast(filter_query as blob)) > 160 or
        instr(filter_query,char(0)) > 0 or
        typeof(random_mode) <> 'text' or random_mode not in ('true_random','deck') or
        typeof(skip_disliked) <> 'integer' or skip_disliked not in (0,1) or
        typeof(created_at) not in ('integer','real') or created_at < 0 or created_at > :timestamp or
        typeof(updated_at) not in ('integer','real') or updated_at < 0 or updated_at > :timestamp or
        not exists (select 1 from stations where id = station_id)) or
    ((select count(*) from station_definitions) > :temporary + 1) or
    exists(select 1 from station_tracks where
        typeof(station_id) <> 'text' or length(cast(station_id as blob)) > 64 or
        instr(station_id,char(0)) > 0 or
        typeof(position) <> 'integer' or position < 0 or position >= :tracks or
        typeof(track_id) <> 'text' or length(cast(track_id as blob)) > :route_id or
        instr(track_id,char(0)) > 0 or
        not exists (select 1 from station_definitions d
            where d.station_id = station_tracks.station_id and d.source_type = 'list')) or
    ((select count(*) from station_tracks) > :tracks * :temporary) or
    exists(select 1 from station_rotation where
        typeof(station_id) <> 'text' or length(cast(station_id as blob)) > 64 or
        instr(station_id,char(0)) > 0 or
        typeof(position) <> 'integer' or position < 0 or position >= :tracks or
        typeof(track_id) <> 'text' or length(cast(track_id as blob)) > :route_id or
        instr(track_id,char(0)) > 0 or
        not exists (select 1 from station_definitions d
            where d.station_id = station_rotation.station_id and d.random_mode = 'deck')) or
    ((select count(*) from station_rotation) > :tracks * (:temporary + 1))
