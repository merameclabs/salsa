-- An rdp target's sound turned off (Guacamole's `disable-audio`): one row for
-- each target whose sessions take none of the host's sound, the adapter joining no RDPSND
-- channel. A target without a row plays its sound. A table of its own, as target_rdp_class is.
CREATE TABLE IF NOT EXISTS target_rdp_audio_off (
  target TEXT PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE
);
