#!/usr/bin/env bash
# The desktop area's black-box checks (checks/README.md).
# areas: desktop
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# VNC server coverage's required Rust tests exist as real tests that aren't ignored (they run in
# gate 00's rust.test): ZRLE's decoding and its malformed data, Tight's (VNC Tight: fill and the
# copy, palette and gradient filters on four streams, and a JPEG, a basic rect over 2048 wide and an
# agent's Tight refused), Tight's JPEG (asked for when the edge says, passed on as SWP's jpeg; one
# of the wrong size, a frame the decoders don't take or too long refused; an agent's session never
# asks; salsa frame draws one and refuses the same), RFB 3.3 and 3.7 (in the handshake's outcomes),
# Apple Remote Desktop authentication (a known vector computed with Python and OpenSSL, and a fake
# ARD server), and the Extended Clipboard (its caps exchange, both directions and its bounds,
# against a fake server) with a ServerCutText over 1 MiB, and ExtendedDesktopSize's SetDesktopSize
# (one size at a time, never one refused; an agent's session never resized), and the keyboard
# extensions against a fake server (no QEMU Extended Key Event before the server's confirmation; the
# server's LED state reaches the session, whose toggles set its lock keys to the page's), and
# VeNCrypt against a fake server with real TLS (X509None, X509Vnc and X509Plain pinned, through to a
# message after the handshake; a wrong pin and none named; anonymous TLS, Plain in clear and a
# pinned target's server without VeNCrypt refused) and by the target's CA (its certificate for the
# host's name or address opened; another name, another CA, a same-named impostor CA and the web
# PKI's roots refused); the certificate a target presented, named in a failed open's Error for its
# admin; a vnc target's CA as the CLI, the config and the admin API take it.
check vnc.tests-required -- bash "$C0/require-rust-tests.sh" \
  rfb_zrle_decodes_into_raw_tiles rfb_rejects_malformed_zrle rfb_tight_decodes_into_raw_tiles \
  rfb_rejects_malformed_tight rfb_handshake_outcomes \
  ard_answer_matches_known_vectors rfb_ard_authentication \
  vnc_extended_clipboard_crosses_utf8_both_ways vnc_extended_clipboard_is_bounded \
  vnc_skips_a_cut_text_too_large_to_read vnc_desktop_resize_asks_the_server_one_size_at_a_time \
  vnc_agent_session_is_never_resized vnc_qemu_key_events_after_the_servers_confirmation \
  vnc_led_state_keeps_the_lock_keys_in_sync rfb_vencrypt_x509 rfb_vencrypt_refusals \
  vencrypt_chooses_what_the_target_can_answer a_failed_open_names_the_certificate_the_target_presented \
  a_certificate_mismatch_names_what_was_presented rfb_tight_jpeg_passes_through_once_asked \
  vnc_agent_session_never_asks_for_jpeg rfb_rejects_malformed_tight_jpeg \
  frame_draws_a_jpeg_rect_of_its_size frame_refuses_a_jpeg_that_isnt_its_rects \
  rfb_last_rect_ends_an_update rfb_vencrypt_x509_by_the_targets_ca target_add_takes_a_vnc_targets_ca \
  inventory_validates_vnc_targets

# Lossy observations' required Rust tests: salsa frame's PNG over max_bytes as a JPEG at the
# qualities in turn, then left out; the media type through the edge (MCP's item, REST's body, the
# evidence's based_on, the approval's screen and its Content-Type), the runner's three vendors and
# the trajectory export's SHA256.jpg.
check lossy.tests-required -- bash "$C0/require-rust-tests.sh" \
  observe_sends_a_jpeg_when_the_png_is_over_max_bytes mcp_desktop_results_carry_the_image_and_one_line \
  desktop_observe_maps_regions_and_reports_the_pointer acts_record_the_observation_they_were_based_on \
  approval_screens_are_served_to_the_approver_alone a_jpeg_screenshot_is_sent_as_a_jpeg \
  trajectory_export_keeps_a_jpeg_s_type

# Desktop secrets' (type_secret's) required Rust tests: a typeable vault secret is released for
# typing once per value, and a new value types again; secret.type's context in a policy (its
# secret_ref and region); type_secret held on every target, its approval binding the field's tiles,
# confirmed and typed (a click at the field's centre, then the value's keys), the value in no
# result, approval or record, the field marked in the recording and blanked in the agent's
# observations until it is gone (the tiles around it changed, or all of its own and one around it;
# from before its first key, and after a call dropped part-way), and a typed value refused; what it
# never types (other actions beside it, a bad ref or region, a secret not typeable or not on the
# target, a policy that allows it without a hold, a hosted client, REST), refused before a person is
# asked; RDP's Shift_L; salsa frame painting the blanks over the image, scaled and in a region; and
# the adapter recording the secret_typed event. What the typing drew (its inks: each group of the
# screen's blocks that changed into something new, not what a scroll only moved) stays blanked after
# the field is gone and wherever salsa frame finds it: a terminal's echo scrolled a line up, the new
# prompt in the field shown, an echo where the terminal's cursor was rather than in the field, a
# typing that wrapped and scrolled the terminal (only the echo blanked, no other line), and a code
# among lines of digits. The field is gone once its line isn't where it was (a terminal's last line
# scrolled away), and the blanks are the desktop's: a new or reopened session on it blanks what an
# earlier one typed. While its line is where it was, nothing around it ends it (a form's answer
# under it); what the typing drew is read once the screen settled, an act that returns no screen too
# (a browser paints the echo after the keys); and text only drawn again (a browser's anti-aliasing
# turned grey when the field took the focus) isn't ink. A field and what was typed are found by what
# is around them, not by their own pixels: a password shown by its Show button, a value selected
# (white on blue) and a terminal's echo selected in reverse video after it scrolled stay blanked,
# the field wherever what is around it moved; the whole page selected keeps it in place by its
# layout; and what is beside it on its rows (a shell's prompt, which comes back on every new line)
# isn't what tells where it is.
# Typing a secret without a person: a field a person confirmed, registered as a target's field
# template through the admin API, lets a type_secret that a policy allows where it matched type with
# no person; a field that changed is held again, and a removed template types nothing.
# The template is checked again at the act's turn: a field that changed after the decision types
# nothing and releases nothing. context.template is what a policy reads, and the store keeps a
# target's templates and drops them with it.
# The desktop player blanks the fields typed into: the recording marks where the edge's blank of a
# typed field ended (secret_field_gone), a stream from a time carries the secret_typed of the fields
# still blanked at its Epoch, the marks' rule (salsa-rec's blanks), and the video salsa replay makes
# has the field grey between them.
# The desktop player and the video grey what the agent's screens greyed: the recording marks what
# each screen the agent is shown greyed when it changed (secret_blanks: the fields where they moved,
# what the typings drew where salsa frame found it, which the observation answers), the adapter
# takes it, a stream from a time carries the last one, the marks' rule takes it in place of what
# came before, and both videos grey it: salsa replay's from the records, and the audit track salsa
# frame encodes live (a typed field from before its first key, then what each screen greyed).
# type_secret's blanks outlast a restart: a desktop's blanks are kept in the store, sealed, so that
# what a type_secret typed stays blanked in a session opened after the server restarted, and in a
# session on any node of a cluster, opened before the typing or after.
# A confirmed type_secret and a blinking caret: a confirmed type_secret types though the agent
# looked again while a caret blinked beside its field (a look that changed only active tiles isn't a
# newer screen for its step); a look that changed the field, or a still tile, leaves it stale, and
# so does a change seen while it animated once it settled on something new, seen again or by the
# act's turn (each look is compared with the one that last counted, and with the screen when the
# step is read); a caret seen blinking in both its states that stopped in either still types.
# And further: a caret the counted look (the type act's result) drew counts as seen blinking in its
# state there once a look or a hold's watch finds it blinking, in any of its pictures; a hold right
# after a change watches the screen, and a bound tile it saw come back (the user name's caret in the
# password's tile row) may show either state at the act's turn, in the binding's check and the
# base's, so the confirmed type_secret types while it blinks and once it stopped; a person typing
# into the password after the hold leaves it stale.
# What a type_secret greys on another field or page: a focus ring the click took away is no ink
# whatever its corners' radius (16 px, a pill's), nor is a field's line under it that only thinned
# (Material's); what is around a secret is in place by its layout only where its blocks keep their
# marks, so another page whose fields are where the form's were has nothing greyed.
check secrets.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_typeable_secret_is_released_for_typing_once_per_value a_policy_reads_a_secret_type_s_ref_and_region \
  type_secret_types_a_vault_secret_once_under_a_confirmation type_secret_types_nothing_it_may_not \
  hosted_clients_may_not_type_secrets rest_never_types_a_secret type_secret_shifts_on_rdp_as_type_does \
  a_blank_ends_when_the_tiles_around_its_field_changed a_field_is_gone_when_what_is_around_it_changes \
  observe_blanks_the_fields_it_is_given recorders_take_evidence_approvals_and_images \
  a_typed_field_is_blanked_before_its_first_key a_fields_ink_is_what_typing_changed_in_it \
  the_rolling_hash_is_the_blocks_own an_echoed_secret_is_found_where_it_scrolled \
  an_observation_blanks_the_secret_where_it_is what_typing_drew_stays_blanked_after_its_field_is_gone \
  an_echo_outside_the_field_is_blanked_where_it_is a_typing_that_scrolls_inks_only_what_it_drew \
  a_code_among_digits_is_blanked_as_it_scrolls a_fields_line_tells_whether_it_is_where_it_was \
  a_field_whose_line_scrolled_away_is_gone a_new_session_blanks_what_an_earlier_one_typed \
  a_fields_blocks_cover_it a_typing_is_read_once_the_screen_settled text_drawn_again_isnt_ink \
  a_shown_or_selected_secret_stays_blanked_where_it_was a_selected_echo_stays_blanked_where_it_scrolled \
  a_typed_field_is_blanked_wherever_what_is_around_it_is a_later_prompt_isnt_blanked_where_an_echo_was \
  an_inks_around_doesnt_nest_on_the_wire a_shape_is_kept_by_other_colours \
  a_selected_echo_with_nothing_around_it_stays_blanked a_fields_around_isnt_what_the_typing_drew \
  a_focus_ring_or_caret_taken_away_isnt_ink a_line_drawn_is_ink_though_a_caret_taken_away_isnt \
  chromiums_forms_show_all_but_the_password an_outline_is_a_rings_whatever_its_corners \
  a_secrets_ink_isnt_painted_on_another_page_laid_out_alike \
  a_registered_field_template_types_without_a_person \
  a_type_secret_under_a_template_types_only_while_its_tiles_show \
  a_policy_lets_a_secret_type_go_without_a_hold_only_under_a_template \
  a_targets_templates_are_put_listed_replaced_and_removed_with_it \
  the_recording_marks_where_a_typed_fields_blank_ends records_from_a_time_carry_the_fields_still_blanked \
  a_typed_field_is_blanked_until_its_end a_typed_field_is_grey_in_the_video_until_its_end \
  a_typed_secret_stays_blanked_after_a_restart a_typed_secret_is_blanked_on_every_node \
  the_recording_marks_what_each_screen_greyed records_from_a_time_carry_what_the_last_screen_greyed \
  a_screens_blanks_are_greyed_until_the_next the_largest_screens_blanks_fit_the_event_bound \
  a_scrolled_echo_is_grey_where_the_agents_screen_had_it the_track_greys_what_the_agents_screens_greyed \
  the_audit_track_greys_what_the_agents_screens_greyed \
  an_echo_that_scrolls_is_greyed_where_it_went_between_the_agents_screens \
  the_recording_marks_where_the_echo_went_between_the_agents_screens \
  a_confirmed_type_secret_runs_while_only_a_caret_blinks_beside_its_field \
  a_look_that_changed_only_active_tiles_animates_into_the_same_screen \
  a_change_seen_while_active_and_again_settled_moves_a_confirmations_step \
  a_confirmed_type_secret_is_stale_once_a_change_seen_flickering_settled \
  a_caret_seen_blinking_then_stopped_leaves_a_confirmations_step \
  a_confirmed_type_secret_runs_once_a_caret_seen_blinking_stopped \
  a_caret_the_counted_look_drew_blinks_in_its_state_there \
  a_holds_watch_teaches_the_lane_what_blinks \
  a_confirmed_type_secret_runs_while_a_caret_blinks_in_its_fields_tile_row \
  what_a_holds_screen_showed_is_no_newer_screen_for_its_step \
  a_confirmed_type_secret_runs_though_a_look_shows_the_spell_checkers_underline

# Watching in depth's required Rust tests (they run in gate 00's rust.test): an admin watches and
# leases any agent's session (another person's agent's, a service principal's, a tty job on a target
# they may not use) and the live list names what to join; a take-over times out after its holder's
# inactivity (`timed_out`), and only the holder's input through the hub puts it off; a watch
# session's adapter hears who holds the lease, and its engine acknowledges the holder's numbered
# input, for typeahead. On an agent's desktop only the holder has a clipboard, under the target's
# policy, and the target is cleared of their text when they leave the lease, when the agent's
# session ends while they hold it (before the server exits), and at the next connection of one that
# ended where no clear could go. The holder alone resizes a watched tty job: the agent's adapter
# resizes its screen at once and its terminal on the target (SIGWINCH), the watch session follows,
# and two resizes end at the newer. Its e2e tests are in watch.spec.ts.
check watching.tests-required -- bash "$C0/require-rust-tests.sh" \
  an_admin_watches_and_leases_any_agent_s_session a_take_over_times_out_after_its_holder_s_inactivity \
  a_watch_session_hears_its_holder_whose_input_puts_the_timeout_off \
  term_echo_ack_goes_to_a_watch_session_s_holder \
  only_the_lease_holder_has_an_agent_desktops_clipboard the_targets_policy_holds_for_the_lease_holder \
  a_holders_text_is_cleared_before_the_agents_session_ends \
  an_agent_desktops_connection_clears_what_an_earlier_one_left \
  vnc_the_clear_before_a_stop_reaches_the_server_first \
  the_lease_holder_resizes_a_watched_tty_job_and_no_one_else_does \
  a_tty_job_s_resize_reaches_its_screen_and_the_job tty_resize_script_resizes_the_job_s_terminal

# require_observer's required Rust tests (they run in gate 00's rust.test): a permit annotated
# `@require_observer` (no value, permits only) names itself in a decision; over MCP and REST an act
# it allows is `observer_required` (retryable, audited `unobserved`, nothing sent) while no person
# watches the session in a visible tab, works while one does, and is refused again when the tab is
# hidden, away or gone, an agent's own live view and an unlisted watch counting for nothing; a
# watched tty job's visible tab observes its shell session; over SWP a terminal attachment's channel
# 2 takes its page's `Visibility` and ignores the rest; an act's rest that reaches a window the
# policy wants watched stops there. Its web unit test: a terminal's connection sends `Visibility`
# after it attaches hidden, and at each change. Its e2e tests are in watch.spec.ts.
check observer.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_permit_requires_an_observer an_act_waits_for_a_person_watching_in_a_visible_tab \
  a_watched_tty_job_s_visible_tab_observes_its_session \
  a_terminal_watcher_s_page_says_whether_it_is_visible \
  an_act_s_rest_is_decided_again_in_the_window_it_reaches
check observer.web.unit-required -- bash "$C0/require-web-tests.sh" \
  "connection.test.ts: a terminal's page says whether it is visible: after it attaches when it isn't, and at each change"

# Invisible monitoring's required Rust tests (they run in gate 00's rust.test): an admin watches
# unlisted only where `[admin] unlisted_watch` allows it, another's session alone, by a launch that
# asks (refused otherwise, and the list offers it to an admin alone); the ticket carries it and no
# other does; over SWP the unlisted join is in no one's participant list but its own (nor Live
# sessions'), across a resume, and is audited as `session.watched_unlisted`; a person's session's
# recording takes its mark and the player shows it.
check unlisted.tests-required -- bash "$C0/require-rust-tests.sh" \
  an_unlisted_watch_is_launched_only_by_an_admin_where_the_server_allows_it \
  an_unlisted_join_s_ticket_says_so_and_no_other_does an_unlisted_watch_is_listed_to_no_one_but_itself \
  an_admins_unlisted_watch_is_audited_and_listed_to_no_one \
  an_unlisted_watch_of_a_persons_session_is_audited_and_marked desktop_agent_sessions_record_calls \
  an_unlisted_watch_is_marked

# Sharing a session's required Rust test (it runs in gate 00's rust.test): only a person's own
# running session is shared (`live_session_share`, audited `session.shared` once), and then a user
# who may use its target launches a join or a resume of it, never unlisted; one who may not is
# refused as if it didn't exist, as everyone was before the share. Its e2e test is app-share.spec.ts
# (the watch, a viewer's, audited `session.watched`).
check sharing.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_shared_session_is_watched_by_who_may_use_its_target

# The ack floor and SMALL_CACHE's required Rust tests: one frame acked every 500 ms, at
# most 30 left unacked; a call's hold lifts it at once (an act's before its drain), and so do a
# watcher and `agent_rate = "full_rate"`; the calls that hold full rate and for how long; an
# agent's session advertises SMALL_CACHE and holds its host to 4,096 slots and 16 MB. On VNC: the
# adapter's requests held and let go, and what a call waits for before it looks.
check floor.tests-required -- bash "$C0/require-rust-tests.sh" \
  the_floor_acks_one_frame_every_500_ms holds_count_until_dropped_or_their_time \
  an_unwatched_agent_desktop_acks_one_frame_every_500_ms full_rate_recording_acks_every_frame \
  desktop_calls_hold_full_rate gfx_agent_session_advertises_and_holds_small_cache \
  vnc_requests_are_paced_by_the_floor an_unwatched_vnc_desktop_s_requests_are_held_and_a_call_catches_up \
  full_rate_recording_holds_no_vnc_request

# The ack floor, black-box on FreeRDP's shadow server: an agent's rdp desktop that no
# one watches draws at most 4 of a 20 Hz animation's frames a second (and at least 1), at least
# twice that while an observe settles; an act beside the animation settles; an observe under the
# floor is the X screen once still; the session holds its host to SMALL_CACHE.
check ack-floor.rdp --timeout 120 -- bash "$C/ack-floor.sh"

# The floor on VNC, black-box on TigerVNC and x11vnc, each under both agent_rates (ack-floor-vnc.sh):
# at most 3 of a 20 Hz animation's frames a second unwatched, every one with a watcher there, and 16
# observes and 16 acts each see what the screen had shown for 200 ms, as fast as at full rate but for
# a round trip to the server, and an act just after a change for the drain's 100 ms.
check ack-floor.vnc --timeout 300 -- bash "$C/ack-floor-vnc.sh"

# Whether a VNC desktop still answers, black-box on TigerVNC 100 ms away and x11vnc (alive-vnc.sh): an
# agent's look costs nothing more at work, one round trip after a pause, and says how long a desktop
# that has stopped with its connection open hasn't answered. The required tests hold the rules.
check alive.vnc --timeout 180 -- bash "$C/alive-vnc.sh"
check alive.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_look_waits_only_after_a_pause_and_says_what_has_no_answer a_vnc_server_that_answers_is_alive \
  a_look_asks_a_vnc_desktop_whether_it_answers a_wait_whose_checks_fail_ends_and_a_slow_one_does_not \
  a_wait_that_sees_no_change_shows_its_model_the_screen a_wait_that_cannot_look_ends_and_says_so \
  a_frame_that_changes_nothing_leaves_a_picture_unchanged \
  a_question_during_a_closer_look_takes_none_of_its_requests

# The lab's hour under the floor (ack-floor-hour-lab.sh), for half a minute on the shadow server
# with a stand-in for the Windows workload, before a Windows host is paid for one: as the lab's
# README runs it, every observe's picture is new, the floor acks about 2 frames a second, an act on
# Pause settles, and the state directory it is given isn't written to (the server runs on a copy in
# RAM: a store on a disk that stalls fails a call); with one observe that gets no token, the run
# goes on to its end, prints what it measured and fails with that one problem; and with its server
# killed, each observe after it is a problem, and the run ends a minute later (20 of them) with what
# it measured, where it had ended in a traceback.
check ack-floor.hour --timeout 480 -- bash "$C/ack-floor-hour.sh"

# Stored readiness on the lab's hosts (rdp-readiness-lab.sh), how it fails, with a salsa that fakes
# `rdp probe`: a probe that stores nothing, as Video or as Text, names the probe and its stderr, and
# a stored line that isn't the cell's names it beside the one wanted; never an exit 1 with nothing
# said. No lab, no build; under a second.
check readiness-lab.fails --timeout 30 -- bash "$C/rdp-readiness-lab-fails.sh"

# RDS deployments' required Rust tests (they run in gate 00's rust.test): a broker's redirect
# followed by FQDN to a listed session host alone, with its routing token and session id, and
# refused otherwise; the Client Cluster Data; the login kept for the host, with a Kerberos login's
# SPN the host's; the session's code as its clientName; an rdp target's session hosts (the CLI, the
# config's form, the API's at its pointer, the store); the dialer dialing only a listed host; and
# OpenRdp carrying them.
check rds.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_redirect_is_followed_to_a_listed_host_by_its_fqdn a_redirect_that_isn_t_to_a_listed_fqdn_fails_closed \
  the_cluster_data_says_what_the_connection_is the_spare_login_is_the_host_s \
  the_client_name_is_the_session_s_code session_hosts_are_dns_names_with_a_port_and_a_pin \
  a_target_s_session_hosts_are_a_set_kept_as_json rdp_session_hosts_are_a_target_s_own_and_kept \
  a_broker_s_session_hosts_are_checked_at_their_pointer dialer_dials_only_a_session_host_its_target_lists \
  rdp_open_carries_a_broker_s_session_hosts rdp_session_hosts_config

# An RDS broker's redirect, black-box (rdp-broker.sh): an agent's session on a broker target
# (salsa-dev testenv rdp-broker) opens on its listed session host, FreeRDP's shadow server, with
# the host's pin; a target without session hosts, a host not listed, a wrong pin and an address
# without an FQDN fail closed.
check rdp.broker --timeout 60 -- bash "$C/rdp-broker.sh"

# Lean sessions watched's required Rust tests (they run in gate 00's rust.test): a joiner promotes a
# lean session whose host resets in-channel (salsa frame from the Epoch asked for, nothing before
# it) and its leaving demotes it after the hold-down, with no Epoch; a refused Epoch, display
# processes that don't start and a full frame budget leave it lean; the supervisor starts a running
# session's display processes and stops them alone.
check lean-watched.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_joiner_promotes_a_lean_session_and_its_leaving_demotes_it \
  a_failed_promotion_leaves_the_session_lean a_lean_session_s_display_starts_and_stops_while_it_runs

# Lean sessions watched, black-box on gate 33's helpers: a lean target whose host resets in-channel
# promoted for a joiner (class full, its display processes running, the joiner's video) and demoted
# 10 s after it left (no Epoch, no display process, the opener's stream whole); one whose host no
# probe asked for an Epoch refuses the join lean_session, saying why, and once probed (no in-channel
# reset) promotes for a joiner at an ARC reconnect.
check lean.watched --timeout 120 -- bash "$C/lean-watched.sh"

# A lean launch's required Rust tests (they run in gate 00's rust.test): with every place in the
# frame budget taken, a person's passthrough open of a full rdp target opens lean (no display
# process), unless `[budget] lean_launch = false`, and a V or vnc open is refused at_capacity; such
# a session's joiner is refused at_capacity until a place frees, then promotes it.
check lean-launch.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_full_rdp_desktop_opens_lean_when_the_budget_has_no_place a_lean_launch_is_promoted_once_a_place_frees

# A lean launch, black-box on gate 33's helpers: with [budget] desktops = 1 taken, a full rdp
# target's passthrough open opens lean (no display process, its stats saying it launched lean
# at_capacity), a joiner is refused at_capacity, and once the place frees a joiner promotes it.
check lean.launch --timeout 120 -- bash "$C/lean-launch.sh"

# A degraded link's required Rust tests (they run in gate 00's rust.test): a full primary whose
# link, after ack shaping, held its acks for 80% of 3 s goes to V and comes back at a forced Epoch
# after 30 s of a healthy link; a shorter deficit, a decode backlog or a hidden page keeps it on
# passthrough; a stream over V's target keeps it on V; the deficit's share and its wake, the
# demand's window and the hysteresis.
check degraded.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_link_short_for_three_seconds_sends_the_primary_to_v_and_back \
  a_short_deficit_or_a_slow_decoder_stays_on_passthrough \
  a_stream_over_the_links_target_keeps_the_primary_on_v \
  the_link_s_deficit_is_its_short_share_of_three_seconds \
  the_demand_is_the_last_five_seconds_bytes the_link_must_stay_healthy_for_thirty_seconds

# A degraded link, black-box (degraded-link.sh): a full primary (the probe) reading 300 kbit/s with
# a video on the desktop goes to V; the link lifted and the screen still, it comes back to
# passthrough at a forced Epoch no sooner than 30 s after, typing reaches the shell and its
# composite is the screen.
check degraded.link --timeout 240 -- bash "$C/degraded-link.sh"

# V on real links' required Rust tests (they run in gate 00's rust.test): the native rung's rate
# control against a simulated bloated link (the target falls to the link with a short queue, follows
# a link that slows, grows on one that speeds up, isn't brought far down by key frames, and leaves a
# fast link's stream alone), what it tells the encoder and a new attachment; an encoder paced to 15
# a second (text nobody types at) grows back on a fast link, a still screen doesn't; the hub's
# `Rate` from its slot's `VideoReceived`s, its hold while too much is in flight, and that hold's end
# by time with nothing arriving; and `salsa encode` retargeting its encoder with no key frame.
check rate.tests-required -- bash "$C0/require-rust-tests.sh" \
  the_target_falls_to_the_link_and_the_queue_stays_short the_target_follows_a_link_that_slows \
  the_target_grows_on_a_faster_link a_key_frame_is_not_a_slow_link \
  a_fast_link_leaves_the_rule_alone rate_reports_and_attachments the_page_s_clock_offset_changes_nothing \
  a_paced_encoder_s_target_grows_back a_still_screen_doesn_t_raise_the_target \
  the_window_s_hold_ends_by_time the_rate_control_s_hold_ends_by_time \
  the_native_rung_s_rate_follows_its_viewer_s_arrivals \
  rate_retargets_the_native_rung_without_a_key_frame

# V under constraint's required Rust tests (they run in gate 00's rust.test): the native rung's
# steps from its CBR's QP over a window (15 pictures a second, then half the picture at 15; a QP
# weighed by the pixels each access unit coded), back with a margin, a step back that fails waiting
# twice as long, and no constraint (or a still screen) as they say; on the encoder against a simulated
# link, a 20 s scroll at 300 kbit/s taking each step, paced to it, the halved picture a new stream
# with a finer QP, the full picture back on a faster link and every picture over the rule; an
# encoder made on a slow link taking a faster one; and over WebTransport a late page clock (a busy
# main thread) cutting nothing where quinn's RTT didn't grow, while a bloated buffer still brings
# the target to the link, and a page that reads slower than the stream settles from its open as fast
# as over WSS.
check constraint.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_qp_near_the_top_takes_fewer_pictures_then_a_smaller_one the_qp_is_the_pixels_not_the_count \
  back_up_with_a_margin a_step_back_that_fails_waits_longer_next_time \
  no_constraint_is_every_picture_and_a_still_screen_keeps_its_step \
  under_constraint_fewer_pictures_then_a_smaller_one an_encoder_made_on_a_slow_link_takes_a_faster_one \
  a_late_page_clock_isn_t_a_queue_over_webtransport a_slow_reader_over_webtransport_settles_from_the_open

# V under constraint, black-box (constraint.sh): a vnc desktop of full-screen video over V to a page
# that reads 300 kbit/s, then lifts: the native rung goes to 15 pictures a second, then a halved
# picture, and the picture keeps coming; once the link lifts the full picture comes back.
check constraint.links --timeout 180 -- bash "$C/constraint.sh"

# RDP on real links' required Rust tests (they run in gate 00's rust.test): a person's session
# connects with AUTODETECT and an agent's with LAN; the adapter answers the target's continuous
# autodetect itself, an RTT answer after the person's round trip and in order, a bandwidth answer at
# the person's link's rate (the target leg's with no bound) over the time the link carries the
# display stream the window became, a bounded queue of waiting RTT answers, and reports the target's
# Network Characteristics Result; what isn't continuous autodetect goes on to IronRDP; the primary's
# smoothed RTT and capacity (a still screen never lowers it, a queue sets it); the hub's rule and
# when it tells the adapter, from a visible primary or from the native rung.
check autodetect.tests-required -- bash "$C0/require-rust-tests.sh" \
  rdp_agent_profile_turns_off_wallpaper_animations_and_blink rdp_client_asks_for_nla_and_the_text_profile \
  an_rtt_request_with_no_link_is_answered_at_once an_rtt_answer_waits_the_link_s_rtt_in_order \
  a_bandwidth_answer_reports_the_link_s_rate a_bandwidth_answer_with_no_bound_is_the_target_leg_s \
  reported_time_is_the_longer_of_the_two a_stop_with_no_start_reports_nothing_measured \
  the_target_s_result_reaches_the_report what_isn_t_continuous_autodetect_passes \
  a_shared_report_keeps_what_was_counted the_edge_s_link_is_an_rdp_session_s_event \
  a_bandwidth_answer_times_the_display_stream_the_window_became rtt_answers_that_wait_are_bounded \
  the_link_s_capacity_and_srtt_for_autodetect the_link_is_the_primary_s_or_the_top_rung_s \
  a_small_change_isn_t_told a_visible_primary_s_link_reaches_the_adapter \
  an_rdp_opener_on_v_bounds_autodetect_by_its_rung

# RDP QoE frame acks' required Rust tests (they run in gate 00's rust.test): each FrameAcknowledge
# is followed by its frame's QoE ack, never ahead of it, with the adapter's StartFrame-to-EndFrame
# time and the edge's render_ms, from version 10 on (the pairing holds in every ack test, the
# re-advertise's frames never acked among them); the primary's decode and render time from Received
# to Presented; and the hub's FramesDone carrying the pacing screen's, the primary's or salsa
# frame's.
check qoe.tests-required -- bash "$C0/require-rust-tests.sh" \
  qoe_acks_follow_their_frames_acks gfx_acks_follow_salsa_frame \
  acks_around_a_reset_keep_the_windows_rules \
  the_primary_s_decode_and_render_time frames_done_carry_the_pacing_screen_s_render_time \
  ipc_acks_and_output_roundtrip

# V paced to the viewer's link, black-box (rate.sh): a vnc desktop of moving video over V to a page
# that reads 800 kbit/s, on WSS and on WebTransport: the native rung's bitrate under the link, a
# short queue, a smooth picture, and WSS as smooth as WebTransport.
check rate.links --timeout 180 -- bash "$C/rate.sh"

# WSS's delivery's required Rust tests (they run in gate 00's rust.test): chunks of the rate × 2 ms
# and unsent bytes of the rate × 5 ms; a cursor behind one chunk of an access unit, in the scheduler
# and in the writer; channels 0-15 first in their order, a batch's ahead of its bulk messages; the
# bulk channels' shares by weight; an attachment's bulk messages before its end, the close frame
# last; and the socket's TCP_NOTSENT_LOWAT set as the rate moves, read back.
check wss.tests-required -- bash "$C0/require-rust-tests.sh" \
  the_sizes_follow_the_rate a_cursor_waits_behind_one_chunk_of_video \
  channels_below_16_go_first_in_their_order bulk_channels_share_the_link_by_weight \
  an_attachment_s_bulk_goes_before_its_end the_close_frame_goes_last \
  the_writer_puts_the_cursor_between_chunks a_batch_s_cursor_goes_ahead_of_its_display \
  the_writer_sets_the_socket_s_unsent_by_the_rate wss_sockets_keep_little_unsent

# WSS's control ahead of its video, black-box (wss-control.sh): a vnc desktop of full-screen video,
# a key frame every 2 s, to a page on an 800 kbit/s line (the harness's link) that pings every 50
# ms: its Pongs at the 95th percentile within 300 ms while the picture keeps coming.
check wss.control --timeout 120 -- bash "$C/wss-control.sh"

# V's encoder's required Rust tests (they run in gate 00's rust.test): the low-delay CBR's VBV (what
# was sent drains at the link's rate; a refinement waits while more than an interval of the link is
# queued, other access units don't), its targets (an interval less half the queue; a key frame a
# quarter second of the link), its model's QP for a key frame and a content access unit, a
# refinement's steps under the QP shown (one to four, as far as the link pays for), and a key frame
# coded again where it would have fit; and on the encoder against a simulated link: a key frame within
# its target, no access unit made over a full VBV, a scroll after a still screen at the link's rate,
# refinement sharpening within the link (on a slow link and at 1920 x 1080 too, for every still
# picture as for the first, and at the rate in force when it goes), a link over the rule left to
# the encoder's own rate control, no burst where the edge's rate crosses the rule, and the CBR taking
# over from the encoder's rate control where it left the stream.
check cbr.tests-required -- bash "$C0/require-rust-tests.sh" \
  the_vbv_drains_at_the_link_s_rate a_refinement_waits_for_the_link \
  targets_are_an_interval_and_a_key_frame_a_quarter_second \
  the_qp_follows_what_the_last_cost a_refinement_sharpens_as_far_as_the_link_pays_for \
  a_key_frame_over_its_target_is_coded_again_where_it_fits a_key_frame_fits_a_slow_link \
  the_stream_makes_what_the_link_carries_with_a_short_queue \
  a_scroll_after_a_still_screen_starts_at_the_link_s_rate refinement_sharpens_within_the_link \
  refinement_sharpens_on_a_slow_link_and_a_large_picture \
  every_still_picture_on_a_slow_link_sharpens_as_the_first_does \
  a_refinement_fits_the_link_at_the_rate_in_force \
  a_link_over_the_rule_leaves_the_encoder_s_rate_control crossing_the_rule_makes_no_burst \
  the_cbr_takes_over_from_the_encoder_s_rate_control_without_a_burst

# V's encoder on a slow line, black-box (cbr.sh): a vnc desktop of full-screen video, a key frame
# every 2 s, to a page on an 800 kbit/s line (the harness's link): the CBR picks the QP, each key
# frame is at most 600 ms of the line, and the picture keeps coming through them.
check cbr.links --timeout 120 -- bash "$C/cbr.sh"

# V's watch rung on per-frame QUIC streams' required tests (the Rust ones run in gate 00's
# rust.test): over WebTransport a watcher's droppable access units ride frame streams of their own,
# naming the frame they follow, which the edge resets once they have waited a frame interval or a
# newer access unit overtakes them (the edge's, against a client that stops reading); the hub sends
# a WebTransport watcher's droppable ones for frame streams, its reference ones and a WSS watcher's
# on channel 17's stream; `VideoFrame.after` round-trips; and the page takes channel 17's frame
# streams a message at a time, drops a reset one's part, and decodes a frame stream's frame only
# right after the frame it names.
check watch-frames.tests-required -- bash "$C0/require-rust-tests.sh" \
  wt_droppable_access_units_ride_frame_streams \
  a_webtransport_watcher_s_droppable_frames_ride_frame_streams swp_golden_vectors
check watch-frames.web.unit-required -- bash "$C0/require-web-tests.sh" \
  "transport.test.ts: channel 17's frame streams: each stream's messages whole, and a reset one's part dropped" \
  "video.test.ts: a frame stream's droppable frame is decoded right after the frame it follows, or dropped"

# V's watch rung on per-frame QUIC streams, black-box (watch-frames.sh): a vnc desktop of moving
# video, watched over WebTransport (one watcher stalls 4 s on a 64 KiB receive window) and WSS: the
# droppable access units on frame streams, reset in the stall, every frame decoded.
check watch-frames --timeout 120 -- bash "$C/watch-frames.sh"

# L1T3 on V's watch rung's required Rust tests (they run in gate 00's rust.test): the watch rung
# encodes three temporal layers, each access unit naming its own, and a decoder takes the
# stream with the middle layer missed; a congested watcher misses the top layer at 64 KiB, the
# middle one at 128 KiB (and every upper-layer access unit after a missed middle-layer one until the
# base layer's next, on a frame stream or not), and goes behind only at a base-layer one.
check watch-layers.tests-required -- bash "$C0/require-rust-tests.sh" \
  the_watch_rung_has_three_temporal_layers \
  a_congested_watcher_misses_the_middle_layer_and_its_picture_keeps_moving \
  a_webtransport_watcher_past_a_missed_middle_layer_gets_no_frame_stream

# L1T3 on V's watch rung, black-box (watch-layers.sh): a vnc desktop of moving video, watched over
# WebTransport on a fast link (three layers, by each temporal unit's layer) and on a link that carries the base
# layer and part of the middle one: the edge misses its top and middle layers, and its picture keeps
# moving, every frame decoded.
check watch-layers --timeout 120 -- bash "$C/watch-layers.sh"

# A watcher's drops from their link's required Rust tests (they run in gate 00's rust.test): a
# watcher on a simulated link slower than the watch rung loses its top layer from the rate its
# VideoReceived arrivals measure, before the edge's queue to it grows, keeps a short queue and a
# moving picture, and tries the top layer again less and less often; the other watcher and the
# opener get every access unit. Over WebTransport, where quinn's path doesn't show a slow page's
# queue, each try of the top layer is as short as over WSS.
check watch-link.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_watcher_s_link_takes_its_top_layer_away_before_its_queue_grows \
  a_watcher_s_try_of_the_top_layer_is_short_over_webtransport

# A watcher's drops from their link, black-box (watch-link.sh): a vnc desktop of moving video,
# watched over WebTransport on a fast link and, answering each frame with its VideoReceived, on a
# link that carries two of the watch rung's three layers: its link takes the top layer away, its
# queue stays short and its picture moves; the fast watcher misses nothing.
check watch-link --timeout 120 -- bash "$C/watch-link.sh"

# A video keeps its frame rate's required Rust tests (they run in gate 00's rust.test): what a
# picture's change looks like, from the brightness steps between neighbouring pixels (text is edges
# close together, bitmap or anti-aliased, dim too; moving pictures are small steps nearly
# everywhere; a flat shape or a few steps are neither), and `salsa encode`'s native rung pacing text
# nobody is typing at and never moving pictures (nor text for a second after them, text that waits
# when one comes, or a change that is neither).
check video-rate.tests-required -- bash "$C0/require-rust-tests.sh" \
  text_is_edges_close_together moving_pictures_are_small_steps_nearly_everywhere \
  a_flat_shape_or_a_few_steps_are_neither the_native_rung_paces_output_nobody_is_typing_at \
  the_native_rung_never_paces_moving_pictures

# A video keeps its frame rate, black-box (video-rate.sh): a vnc desktop and an rdp one playing a
# 30 fps video, each opened over V by a person who gives no input. On vnc `salsa encode` makes at
# least 28 pictures a second (it made 15); on rdp, 14 of every 15 the shadow server drew.
check video.rate --timeout 120 -- bash "$C/video-rate.sh"

# The audit track's required Rust tests: salsa frame's track on its grid (size and IDR at the first
# picture, changes, a key frame a minute) and through its serve loop; the hub's records and the
# track's end where its display fails, none without the policy; the adapter's audit records; the
# muxer's whole track and why another isn't; the edge's video and the CLI's export from the track
# with no replay, and the edge's replay of a track that stopped.
check audit-track.tests-required -- bash "$C0/require-rust-tests.sh" \
  the_track_starts_at_the_first_picture_and_sends_changes_and_a_key_frame_a_minute \
  frame_sends_the_audit_track_once_asked \
  the_audit_track_goes_to_the_recording_and_ends_where_its_display_fails \
  no_audit_track_without_the_policy desktop_agent_sessions_record_calls \
  a_whole_audit_track_is_muxed_and_the_rest_says_why_not audit_records_have_their_three_shapes \
  a_recording_with_an_audit_track_is_its_video_with_no_replay \
  a_recording_whose_audit_track_stopped_is_replayed \
  a_recording_with_an_audit_track_exports_without_a_replay

# The audit track, black-box (audit-track.sh): a vnc desktop under `[recording] audit_track =
# true` records it (its size and codec, then a key frame), salsa frame's stats count it, and the
# recording's video, the CLI's export and the edge's alike, is muxed from it with no replay: AV1
# at the desktop's 1024 x 768 to ffprobe.
check audit.track --timeout 60 -- bash "$C/audit-track.sh"

# A still screen's own pixels over the video (`Exact`): the encoder names what each access unit
# codes and says when its picture is settled, salsa frame makes the parts, the hub keeps what is
# stale; and a Tight JPEG larger than its rect's pixels, which TigerVNC sends, is taken.
check exact.tests-required -- bash "$C0/require-rust-tests.sh" \
  an_access_unit_names_what_it_codes_and_the_rung_says_when_it_is_settled \
  a_plain_picture_comes_exact_a_row_of_tiles_at_a_time only_what_is_asked_for_and_plain_is_sent \
  a_budget_leaves_the_rest_for_the_next_ask stale_is_what_access_units_coded \
  a_settled_native_rung_s_viewer_is_sent_the_screen_exact a_far_rdp_opener_is_served_v_in_passthrough_s_place \
  a_held_open_starts_no_rung_before_it_goes_on \
  rfb_tight_takes_a_thin_jpeg_larger_than_its_pixels
# Black-box (exact.sh): a vnc desktop of coloured text, opened over V by a probe that takes
# `Exact`: the parts cover the screen and are the X screen's pixels, a key brings a few tiles
# again, and a client that doesn't say it takes them gets none.
check exact --timeout 90 -- bash "$C/exact.sh"

# Salsa's own H.264 is a cargo feature that no shipped build has (h264-feature.sh): from the
# manifests and the build scripts, no OpenH264 in `salsa` by default, and no feature named by
# `just release`, the quick-start bundle or the container image.
check h264.feature -- bash "$C/h264-feature.sh"

# VNC server coverage, black-box: VNC servers beyond x11vnc. TigerVNC in RFB 3.8 and 3.3, with VNC
# authentication and without; Tight (VNC Tight) from TigerVNC and from x11vnc, over its fill,
# palette and copy forms, each picture equal to the X server's own screenshot.
check vnc.servers --timeout 600 -- bash "$C/vnc-servers.sh"

# Tight's JPEG, black-box, against TigerVNC: a person's probe over passthrough on the loopback (a
# LAN) is served V, comes to passthrough at a forced Epoch, and its adapter asks for JPEG; a smooth
# picture drawn then reaches it as Tight's JPEG, passed through, and its picture, decoded from those
# JPEGs, is the gateway's (salsa frame's, for V and the recording), and not xwd's; a watcher on V.
check vnc.jpeg --timeout 180 -- bash "$C/tight-jpeg.sh"

# Tight's JPEG through a video, black-box (tight-jpeg-video.sh): TigerVNC playing testsrc2 to a
# person's probe on passthrough with JPEG on, its pointer moving, 70 s; the session stays up and JPEG keeps coming
# (TigerVNC's LastRect marker after an update of 0 rects, which once failed it as target_protocol).
check vnc.jpeg-video --timeout 240 -- bash "$C/tight-jpeg-video.sh"

# VNC VeNCrypt, black-box, against TigerVNC with a self-signed certificate: X509Vnc (its picture
# xwd's) and X509None open pinned; a wrong pin, and none, are certificate_mismatch naming the
# certificate; a wrong password inside TLS is auth_failed; TLSVnc alone is target_unsupported;
# X509Plain's user and password reach the server, whose PAM refuses them (auth_failed).
check vnc.vencrypt --timeout 120 -- bash "$C/vnc-vencrypt.sh"

# Proxmox consoles' required Rust tests: a console told by its URL (a guest's vncwebsocket with no
# query); the ticket flows against an in-test stand-in of the API (a VM's vncproxy after its
# status, with the target's headers; a terminal's termproxy; a guest that isn't running, a refused
# token and any other refusal, each with its word and Proxmox's own; an answer that isn't the
# API's); termproxy's framing and login; the words a failed open carries; an ssh target at a
# console taking no SSH account (the CLI's checks, the config's and the admin API's document,
# both ways), a container's console refused as a vnc target, and Test connection opening a
# console's terminal as a person's session does.
check proxmox.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_proxmox_console_is_a_guests_vncwebsocket_with_no_query \
  a_vms_ticket_is_vncproxys_asked_once_the_vm_is_seen_running a_terminals_ticket_is_termproxys \
  a_guest_that_isnt_running_fails_with_that_reason_before_any_ticket \
  a_refused_token_fails_auth_with_proxmoxs_words another_refusal_carries_proxmoxs_message \
  an_answer_that_isnt_the_apis_is_unreachable a_terminals_input_and_size_are_termproxys_messages \
  a_terminal_logs_in_with_its_ticket_and_waits_for_ok \
  a_proxmox_console_that_didnt_open_says_why_by_its_first_word_with_its_own_code \
  a_proxmox_consoles_terminal_takes_no_ssh_account a_proxmox_console_in_the_config \
  a_proxmox_consoles_terminal_round_trips_its_settings a_proxmox_consoles_terminal_is_tested_as_a_persons_session

# Proxmox consoles, black-box, against `salsa-dev testenv proxmox` (a stand-in for a Proxmox VE
# node's API): a VM's console opens as a desktop and a container's as a terminal, by the API's
# calls in order; an agent opens the VM's and is refused the terminal; a stopped VM, a wrong token
# and a missing VM each fail with their reason; the token and the tickets are in no log.
check proxmox.consoles --timeout 120 -- bash "$C/proxmox.sh"

# The Extended Clipboard, black-box: a text Latin-1 can't hold (`héllo ✓ 世界`) crosses both ways
# with TigerVNC, and a 2 MiB cut text, TigerVNC's and a plain ServerCutText from a fake server,
# leaves the session open with a `size` notice.
check vnc.clipboard --timeout 600 -- bash "$C/vnc-clipboard.sh"

# The VNC keyboard extensions, black-box: against TigerVNC (-RawKeyboard), keys typed with their
# scancodes as QEMU's Extended Key Event reach X by them, and Caps Lock turned on on the server is
# turned back to the page's before the first key; x11vnc, beside it, types keysyms.
check vnc.keyboard --timeout 120 -- bash "$C/vnc-keyboard.sh"

# VNC pacing's required Rust tests (they run in gate 00's rust.test): the adapter holds its requests
# while a viewer's link is full, and none on a link that never fills; against a fake server with
# ContinuousUpdates and Fence it answers the fences, enables continuous updates where an incremental
# request would go, and ends them first for a hold, a refresh and a new size; an agent's session
# takes neither message, and a Fence is bounded. The hub tells a person's vnc adapter that the
# opener's link is full at its rate control's window, never before, and that it has room when the
# bytes arrived or the hold's time passed; a fast link, and an rdp desktop, tell it nothing.
check vnc.pacing.tests-required -- bash "$C0/require-rust-tests.sh" \
  vnc_requests_wait_for_a_full_link vnc_continuous_updates_with_a_server_that_has_them \
  vnc_fences_and_continuous_updates_are_checked \
  a_vnc_opener_s_full_link_holds_its_adapter_s_requests a_fast_link_holds_no_vnc_request

# VNC pacing's two extensions, black-box: TigerVNC's Xvnc sends its updates unasked (continuous
# updates enabled, its fences answered, a scrolling xterm's frames with no request for them);
# x11vnc, beside it, is paced by requests.
check vnc.pacing --timeout 120 -- bash "$C/vnc-pacing.sh"

# VNC pacing on a slow link, black-box (vnc-pacing-link.sh): moving video on TigerVNC and on
# x11vnc, each opened over V by a page that reads 300 kbit/s: the adapter holds its requests for
# the link (TigerVNC's continuous updates end and start again), and the picture goes on; on a
# fast link nothing is held.
check vnc.pacing.link --timeout 240 -- bash "$C/vnc-pacing-link.sh"

# The Salsa client, black-box: a client target reached through `salsa-client`, which dials out.
# The client downloaded from /download/ is the build's; it enrols with a code made by `salsa target
# code`, once; a person's desktop and an agent's observe reach the testenv through it; a client
# whose VNC server is down fails the open with its reason, and `salsa-client run --vnc` points it at
# one that is up, and saves it; removing the target ends the open session and the client, which
# deletes its enrolment and exits 3.
check client.e2e --timeout 300 -- bash "$C/client.sh"

# The client's own desktop server, black-box: the client's own RFB server, which the Windows client
# runs over each stream with no VNC server on the computer, here on its test pattern: Salsa's
# adapter opens a person's desktop on it, and an agent's click, text and Ctrl+C reach the screen as
# Windows would be sent them; removing the target stops the client.
check client.own --timeout 120 -- bash "$C/client-own.sh"

# The files of a computer through its Salsa client, black-box: the client linked to one node and the
# person's desktop on another, with nothing set up on the computer. Files of 0 bytes, 1 byte, a byte
# more than a part and an odd name go up and down with the same SHA-256; an upload broken off and a
# download cut go on; a cancelled upload leaves nothing; a big file grows no process by 64 MB; the
# link's node drained under a download cuts nothing; `--files off` is said and kept to.
check client.files --timeout 180 -- python3 -I "$C/client_files.py"

# The same with a file of 4.5 GB, past what 32 bits count and what any process could hold.
check client.files.large --timeout 900 -- python3 -I "$C/client_files.py" --mb 4500

# A desktop's files over the SSH target it names (`files_via`), black-box: nothing named is
# `needs_setup`; files go up and down with the same SHA-256 by that target's own login; a big one
# grows no process by 64 MB; taken off by an admin, the connection ends by itself; a wrong host key
# and an sshd with no SFTP are said, and the desktop goes on.
check files.via --timeout 180 -- python3 -I "$C/files_via.py"

# The same with a file of 4.5 GB.
check files.via.large --timeout 600 -- python3 -I "$C/files_via.py" --mb 4500

# A shell through the Salsa client, black-box: an ssh target reached through a client target's Salsa
# client, which relays the computer's sshd (the test sshd) over the link that carries its desktop:
# one enrolment; a person's terminal, an agent's shell_run and the desktop through it; a computer
# that is no client target and a host CA refused; removing the client target ends the open terminal
# and the client, and a shell_run then says why.
check client.shell --timeout 120 -- bash "$C/client-shell.sh"

# Fleet enrolment, black-box: one enrolment key (`salsa target key add`), the same `salsa-client
# enrol URL --key KEY` on each computer: a computer with its desktop and its shell (the test sshd,
# its principal written by --principals) in floor-3, its client connected, a terminal and a desktop
# through it; two computers of one name told apart; the command run again sends nothing and keeps
# its target; --ssh off its desktop alone; each refusal its own exit code (no such key, revoked,
# ended, at its cap, its rate, a host name that can't name a target, no host key); revoking the key
# cuts off nothing it enrolled; a key with --admit: a computer that waits opens for nobody, admitted
# it opens, refused it is gone and its client stops; the audit log has each enrolment with its key.
check client.keys --timeout 120 -- bash "$C/client-key.sh"

# The client's self-update, black-box: three computers on an older build of the client; a new build
# in [client] downloads is offered to none with updates off; unsigned, or signed by another
# instance's key, it is refused by the computers offered it, which stay as they are, and halted; a
# signed stand-in that exits at its start is tried by two at most, which come back on their build
# and link within two minutes, and the third is never offered it; the signed build is taken by all
# three (one after its open desktop session ends, which isn't cut); a share of 34% holds a newer
# build to one of three; the audit log has the choices and the halts.
check client.update --timeout 300 -- bash "$C/client-update.sh"

# A client follows its server's certificate, black-box: [tls]'s files replaced and the server
# restarted, a client that runs and one that was off meanwhile pin the new certificate and no
# longer the old; a thief of the old certificate's key can't move a client that still trusts it, and
# hears nothing from one that has followed; a client that was off until the server kept the old one
# no more sends nothing, says to enrol again, and does with a new code.
check client.cert --timeout 180 -- bash "$C/client-cert.sh"

# The client as a service on Linux, black-box, with a stand-in for systemctl: enrolled with
# --service, it runs from a copy of its own with no window, comes back when it is started again, is
# made from an enrolment kept too, and takes its service away once it is removed in Salsa.
check client.service --timeout 180 -- bash "$C/client-service.sh"

# Fleet enrolment at a floor's scale (4 s at a load of 13): with one key, 200 computers enrol into
# floor-3 through the build's salsa-client, 8 at a time, and link: each with its shell in floor-3,
# all connected (the admin API's floor-3, a page at a time), one opened at random (terminal and
# desktop), and the 201st refused at the key's cap.
check client.fleet --timeout 300 -- bash "$C/client-fleet.sh"

# Fleet enrolment's required Rust tests: the store's (200 computers into a folder with their shells,
# the names, the refusals that write nothing, the rate and the cap, admission, a key that follows
# its folder), the edge's (the router's answers, and a flood of a leaked key bounded while a
# person's request is answered, never an admin's target taken over, a computer with no shell's
# desktop alone) and the client's (the host name, the exit codes, the host key's pin, the principal,
# the rate's wait, the command line, `--ssh off` said, an enrolment run again sending nothing).
check fleet.tests-required -- bash "$C0/require-rust-tests.sh" \
  one_key_enrols_two_hundred_computers_into_a_folder \
  two_computers_of_one_name_get_two_and_a_desktop_key_makes_no_shell \
  each_refusal_says_which_and_writes_nothing a_key_enrols_at_most_its_rate_a_minute_and_its_cap_in_all \
  a_computer_waits_for_an_admin_until_admitted_or_refused a_key_follows_its_folder \
  a_key_enrols_through_the_router_and_a_flood_of_it_is_bounded \
  a_host_name_gives_its_target_s_name_or_is_refused_here each_refusal_has_its_own_exit_code \
  a_host_key_s_pin_is_ssh_keygen_s a_principal_is_added_once a_key_s_rate_is_waited_out_within_the_budget \
  a_key_s_enrolment_takes_its_options a_key_s_enrolment_never_takes_over_a_target_that_is_there \
  a_key_s_expiry_is_a_number_and_a_unit a_computer_with_no_shell_enrols_its_desktop_alone \
  a_computer_with_no_shell_says_so a_key_s_enrolment_run_again_sends_nothing

# The Windows client's download: tools/client/bundle.sh serves a Windows build only when it is
# salsa-client, x86-64, and imports Windows' own DLLs alone, on stand-in PE programs (fake_pe.py):
# one of kernel32 and the UCRT is served byte for byte; one importing vcruntime140.dll, a 32-bit one
# and another program are refused, with the reason.
check client.pe -- bash "$C/client-pe.sh"

# T9 on the reference machine: six agents' rdp desktops at 1280 x 800 on FreeRDP's shadow server,
# each with a ticker drawing 4 times a second, each agent observing every 3 s and acting every 9 s,
# for 60 s, under the ack floor and then under full-rate recording. Salsa's CPU (salsa serve and
# every process under it) over the run gives the agents a 16-vCPU host holds; the desktops' own
# processes aren't counted. The run on 16 vCPU, beside gate 42's density.sh, is the lab's.
measure t9 --timeout 900 -- bash "$C/t9.sh"
metric t9 t9_agents_per_16_vcpu .paced.agents_per_16_vcpu ge 200 agents "T9: at least 200 agents per 16 vCPU with paced recording and one observe per 3 s. Expected about 700 on the reference machine (486 at full rate)"
metric t9 t9_act_overhead_p50 .paced.act_overhead_ms.p50 le 100 ms "T9: observe-after-act <= settle + 100 ms at p50"
metric t9 t9_floor_ratio .floor_ratio le 0.3 ratio "the ack floor: the host's frames with paced recording over those at full rate, the acts' full-rate windows in both. Expected about 0.13 (4 against 32 a second)"
metric t9 t9_full_rate_samples .full_rate.act_overhead_ms.n ge 10 acts "full-rate recording measured too"

# T9 on a 16-vCPU machine in the AWS lab (an m7i.4xlarge, 64 GB), the record of the lab's density
# run (`--measure t9 --desktops OTHER`): 200 agents' sessions held at once, under paced and under
# full-rate recording, their desktops on a second machine (200 shadow servers don't fit beside Salsa
# on 16 vCPU), so the box's CPU is Salsa's and the agents' client's; measured at a commit of this
# history, every agent's call every 3 s kept up; at least 200 agents per 16 vCPU with paced
# recording and observe-after-act at most 100 ms over its settle at p50. The full-rate run holds as
# many sessions as the desktops' machine draws at full rate, and the hosts' frames under the floor
# are at most 0.3 of those it then drew.
check t9.record -- python3 -I "$C/t9-record.py"

# The audit track's cost (S7's density numbers, T5f): gate 25's 1080p office stream (typing and
# scrolling, a V viewer, every CPU awake) with `[recording] audit_track = true`. Its encoder is
# salsa frame's, so its CPU and memory are in frame_cpu_pct and frame_mb, beside gate 25's readings
# without it (0.1 % and about 20 MB).
measure office_audit --timeout 600 -- env SALSA_OFFICE_TOML=$'[recording]\naudit_track = true' \
  bash "$REPO_ROOT/checks/25-v-gateway-h264/office.sh"
metric office_audit audit_frame_cpu .frame_cpu_pct le 4 % "T5f: decode <= 10% of a core per active session; the audit track's encodes are salsa frame's. Every CPU awake; expected about 1.6 (0.1 without the track)"
metric office_audit audit_frame_memory .frame_mb le 60 MB "T5f: <= 60 MB per full 1080p session (PSS plus the picture memfd), its encoder included. Expected about 49 (about 20 without the track; a Progressive session's 52 became 81 with it, over T5f, so the policy is off by default)"
metric office_audit audit_kbps .audit.kbps le 400 kbps "the audit track's bitrate, what it adds to the recording: expected about 86"
metric office_audit audit_pictures .audit.pictures ge 30 pictures "the audit track's pictures in the window: 2 a second at most, while the screen changes"
