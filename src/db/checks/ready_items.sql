select exists(select 1 from reader_items i
where i.status = 'ready' and (
    i.segment_count <> (select count(*) from reader_segments s where s.item_id = i.id) or
    i.audio_bytes <> coalesce((select sum(s.audio_bytes) from reader_segments s
        where s.item_id = i.id and s.status = 'ready'), 0) or
    abs(i.total_duration-coalesce((select sum(s.duration) from reader_segments s
        where s.item_id = i.id and s.status = 'ready'), 0)) > 0.001 or
    (i.segment_count > 0 and (
        (select min(s.segment_index) from reader_segments s where s.item_id = i.id) <> 0 or
        (select max(s.segment_index) from reader_segments s where s.item_id = i.id) <> i.segment_count-1
    ))
))
