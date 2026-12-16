-- 収集の状態と、run ごとの「どこまで確かめたか」。時刻は UNIX 秒。

-- 収集の状態が変わった所。いちばん新しい行が、今の状態。
create table collector_events (
  id         integer primary key,
  at         integer not null,
  state      text not null,
  reason     text,
  -- 自分で決めた窓を使い切った時の、窓の長さ（秒）。
  window     integer,
  -- 待っている時の、また送れるようになる時刻。待ちが延びれば書き替える。
  resumes_at integer
) strict;

-- 収集が最後に動いていた時刻。途絶えたら、合図が無くても止まったと分かる。
create table collector_heartbeat (
  id integer primary key check (id = 1),
  at integer not null
) strict;

-- この試みの姿を、GitHub から最後に受け取った時刻。
alter table attempts add column seen_at integer not null default 0;
-- 今の姿になってから、job を聞いたか。聞いていなければ、job が無いのか、まだ知らないのかは分からない。
alter table attempts add column jobs_known integer not null default 0;
update attempts set
  seen_at = updated_at,
  jobs_known = exists(select 1 from jobs where jobs.run_id = attempts.run_id and jobs.attempt = attempts.number);
