#!/usr/bin/env bash
# The app area's black-box checks (checks/README.md).
# areas: app
# shellcheck source=../../tools/checks/gatelib.sh
source "$REPO_ROOT/tools/checks/gatelib.sh"
C="$GATE_DIR"
C0="$REPO_ROOT/checks/00-walking-skeleton"
export SALSA_BIN="$REPO_ROOT/target/release/salsa"
export SALSA_DEV_BIN="$REPO_ROOT/target/release/salsa-dev"

# The live sessions' and the audit log's required Rust tests exist as real tests that aren't ignored
# (they run in 00.rust.test); their e2e tests are app-live.spec.ts and app-live-a11y.spec.ts.
check live.tests-required -- bash "$C0/require-rust-tests.sh" \
  live_sessions_list_newest_first_to_admins_and_auditors an_admin_ends_a_live_session_and_it_is_audited \
  an_admin_may_launch_a_watch_of_anothers_session \
  the_audit_log_filters_by_who_what_and_when_and_exports_json_lines
# The live sessions' thumbnails' required Rust tests; their e2e tests are app-live-thumbs.spec.ts
# and app-live-a11y.spec.ts.
check live.thumbs-tests-required -- bash "$C0/require-rust-tests.sh" \
  thumbnails_are_a_desktops_still_or_a_terminals_text thumbnails_ask_for_stills_while_read_and_say_their_age

# The live sessions and the audit log, black-box in login mode: the list follows a person's sessions
# as they start and end; an admin ends one, which its person sees as Closed ended_by_admin, audited;
# the audit log filtered by what, who and when, and exported as JSON Lines; an auditor's reads and
# refusals; anyone else refused; no sign-in 401. (56.admin.refused reads every /admin/ operation
# from the contract, admin_live_session_end among them.)
check live.api --timeout 600 -- bash "$C/live.sh"

# The access sweep's required Rust test; its e2e test is app-access.spec.ts.
check access.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_revoked_role_or_a_removed_target_ends_the_sessions_it_authorized \
  a_removal_here_ends_its_targets_sessions_at_once_saying_it_was_removed \
  deleting_a_target_ends_its_sessions_here_at_once_saying_it_was_removed

# The access sweep, black-box in login mode: a role taken from a person or from a target, and a
# removed target, end the sessions they alone allowed (Closed access_revoked, or target_removed for
# the removed target; an agent's next call session_expired, saying why), audited; the others go on.
check access.api --timeout 600 -- bash "$C/access.sh"

# The login sweep's required Rust tests; its e2e test is app-sign-out-sessions.spec.ts.
check signout.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_sign_out_or_an_expiry_detaches_the_connections_it_launched live_logins_are_the_valid_sessions_by_id \
  a_launched_ticket_carries_its_sign_in

# The login sweep, black-box over SWP in login mode: a browser's sign-out, and its sign-in's expiry,
# close the connections it launched with 4004; the same person signed in again resumes the session,
# anyone else can't; another browser's connection goes on.
check signout.api --timeout 600 -- bash "$C/signout.sh"

# Agents' access's required Rust tests exist as real tests that aren't ignored (they run in
# 00.rust.test); its e2e tests are app-agents.spec.ts, app-agents-needs.spec.ts and
# app-agents-a11y.spec.ts.
check agents.tests-required -- bash "$C0/require-rust-tests.sh" \
  an_admin_makes_changes_and_removes_service_principals_by_tag an_admin_reads_checks_and_sets_the_policy_by_tag \
  an_admin_kills_and_lifts_any_agent

# Agents' access, black-box in login mode: a principal made from its public key works with salsa
# exec at once; a kill mid-call, enforced before its answer, and its lift; a policy set by its tag
# holds the principal's next command; a removal; each change audited as the admin, and refused to
# anyone else. (56.admin.refused reads every /admin/ operation from the contract, agents' access's
# ten among them.)
check agents.api --timeout 600 -- bash "$C/agents.sh"

# A person's own agents' access: its required Rust tests (they run in 00.rust.test); its e2e tests
# are app-mine.spec.ts and app-mine-a11y.spec.ts.
check mine.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_person_makes_lists_and_revokes_connector_tokens a_person_kills_lifts_and_revokes_their_apps \
  a_person_s_operations_take_a_sign_in_alone a_list_s_cursor_holds_when_a_token_is_made_between_pages

# A person's own agents' access, black-box in login mode: a connector token made through
# /api/v1/me/, alice's alone, working at /mcp; her kill closes its session and refuses its next
# call, and her lift lets it run; an admin's kill isn't hers to lift (403); revoked, its next call
# is refused; a consent's app listed and revoked; each change audited as alice.
check mine.api --timeout 600 -- bash "$C/mine.sh"

# The required Rust tests for a person turned off or removed (they run in 00.rust.test).
check person-gone.tests-required -- bash "$C0/require-rust-tests.sh" \
  turning_a_person_off_stops_their_agents_jobs removing_a_person_stops_their_agents_jobs

# A person turned off or removed, black-box in login mode: alice's connector token's jobs, one in a
# session open on dev-ssh and one whose session on lab-ssh it closed, have stopped on the target
# once carol (an admin) has turned alice off, and once she has removed her; each audited
# agent.stopped as carol, with no kill left in force.
check person-gone.api --timeout 600 -- bash "$C/person-gone.sh"

# The consent page's required Rust tests (they run in 00.rust.test); its e2e tests are
# app-consent.spec.ts and app-consent-a11y.spec.ts.
check consent.tests-required -- bash "$C0/require-rust-tests.sh" \
  the_app_reads_and_decides_an_authorization_request a_request_read_on_one_page_is_decided_on_the_other

# The consent page in the app, black-box in login mode: /oauth/authorize's 303 to /app/consent/ID;
# an authorization request read and decided through /api/v1/me/ as alice alone (bob's 404, a token's
# 401, a cross-site 403), narrowed to one target, its code exchanged and the app listed as hers; a
# remembered consent's redirect, bob's deny, an unknown app refused; audited.
check consent.api --timeout 600 -- bash "$C/consent.sh"

# The live sessions' thumbnails, black-box in --dev: a changing desktop's thumbnail, a JPEG whose
# Salsa-Age-Ms is at most 800 on every read, and the reads made the stills. (live.api reads a
# terminal's thumbnail as an admin and an auditor, and a person's refusal.)
check live.thumbs --timeout 300 -- bash "$C/thumbs.sh"
# The same, then no stills 5 s after the last read though the picture changes: 7 s of waiting on
# the product's clock, so it is deep (gates.toml).
check live.thumbs-idle --timeout 300 -- bash "$C/thumbs.sh" --idle

# No route of the app scrolls sideways or overflows at 1280 or 768 (app-overflow.spec.ts once, the
# measure the harness's `browser overflow` prints), for every change to the app, not only one that
# edits the spec: a layout's change breaks pages whose own spec files it doesn't touch.
check overflow --timeout 300 -- bash "$C/overflow.sh"

# The admins' views of agents' access: their required Rust tests (they run in 00.rust.test); their
# e2e tests are app-agents-admin.spec.ts and app-agents-admin-a11y.spec.ts.
check admin-views.tests-required -- bash "$C0/require-rust-tests.sh" \
  an_admin_pre_registers_lists_and_removes_hosted_clients an_admin_lists_and_revokes_every_person_s_connector_tokens \
  the_settings_show_the_budgets_and_never_a_secret

# The admins' views of agents' access, black-box in login mode with a secret in each place the
# configuration has one ([oidc]'s client secret, [tls]'s key, a webhook witness's URL's
# credentials): the settings show [limits] with its defaults and ranges and none of them; a hosted
# client pre-registered by carol (an admin), allowed by alice, alice's agent of it killed and
# lifted, and the client removed, its token refused at its next call; alice's connector token listed
# for carol and revoked, refused at /mcp; each change audited as carol. (56.admin.refused reads
# every /admin/ operation from the contract, these six among them.)
check admin-views.api --timeout 600 -- bash "$C/admin-views.sh"

# Agents in the app's required Rust tests (they run in 00.rust.test); its e2e tests are
# app-runs.spec.ts and app-runs-a11y.spec.ts.
check runs.tests-required -- bash "$C0/require-rust-tests.sh" \
  providers_are_put_by_tag_and_used_by_role base_urls_are_https_or_loopback_http \
  claude_s_members_become_salsa_s_actions calls_salsa_can_t_run_say_why \
  the_toolset_s_and_the_old_tool_s_calls_are_read only_the_api_s_paths_and_betas_pass \
  calls_are_said_in_words a_run_that_can_t_open_its_target_fails_and_says_why \
  a_provider_request_carries_the_key_and_counts_its_tokens \
  a_runner_s_request_is_held_within_a_bound a_person_has_a_bounded_number_of_runs_going \
  events_are_read_after_any_sequence_number \
  turning_a_user_off_ends_their_sessions_and_their_agents \
  a_200_that_isn_t_a_messages_answer_ends_the_run_failed \
  a_provider_s_200_is_a_messages_answer_or_says_what_it_lacks an_event_s_text_is_plain \
  a_command_s_result_is_its_status_and_output_without_the_summary_line \
  an_answer_is_read_by_its_stop_reason_before_its_content \
  a_person_s_messages_wait_for_the_model_s_next_turn \
  task_done_alone_ends_the_run_and_is_answered_by_the_loop

# Agents in the app, black-box in --dev with checks/app/vendor.py replaying Claude's transcripts: a
# run through the sandboxed runner on gate 30's fake desktop (its steps as events, its act in the
# session's recording, the key in no answer, log or file but the keys process's); on the test sshd
# with the shell tool; an act held on a prod target, confirmed in place and run once, then declined
# and never run; a budget that ends a run before it acts; a stop that closes the run's session and
# its runner; a stop that ends the command the run runs on the target; a provider's 200 that isn't a
# Messages answer, which fails the run, as an answer cut off at its token limit does (its call not
# run), while one with no words ends it done and says so; a terminal run's steps as a person reads
# them; a task begun in a short chat: the model asks, the run waits for the reply, and a message
# sent mid-run reaches the model's next turn; and the runner's sandbox, which kills socket and
# connect.
check runs.desktop --timeout 600 -- bash "$C/runs.sh" desktop
check runs.terminal --timeout 600 -- bash "$C/runs.sh" terminal
check runs.confirm --timeout 600 -- bash "$C/runs.sh" confirm
# Black-box in --dev: an OpenAI provider (the Responses API, the fake vendor replaying transcript.py
# --vendor openai) on the fake desktop, its safety-checked act held, run once confirmed and only
# then acknowledged, never when declined; and on the test sshd with the shell tool; the key a bearer
# token, in no answer, log, event or file.
check runs.openai-desktop --timeout 600 -- bash "$C/runs.sh" openai-desktop
check runs.openai-terminal --timeout 600 -- bash "$C/runs.sh" openai-terminal
# Black-box in --dev: a Gemini provider (the Interactions API, the fake vendor replaying
# transcript.py --vendor gemini) on the fake desktop, its 0–999 grid's click at the screen's middle,
# its require_confirmation held, run once confirmed and only then acknowledged, never when declined;
# and on the test sshd with the shell tool; the key in x-goog-api-key, in no answer, log, event or
# file.
check runs.gemini-desktop --timeout 600 -- bash "$C/runs.sh" gemini-desktop
check runs.gemini-terminal --timeout 600 -- bash "$C/runs.sh" gemini-terminal
check runs.budget --timeout 600 -- bash "$C/runs.sh" budget
# The prompt cache's required Rust tests (they run in 00.rust.test): where a request's markers go,
# that a run however long carries three and keeps none, the block that takes none; and that a run's
# system prompt and tools are the same bytes at every request.
check runs.cache-tests-required -- bash "$C0/require-rust-tests.sh" \
  a_request_marks_its_system_prompt_and_the_ends_of_its_last_two_user_turns \
  a_run_however_long_carries_three_markers_and_keeps_none a_block_that_takes_no_marker_is_passed_over \
  a_run_s_system_prompt_and_tools_are_the_same_at_every_request
# The prompt cache: every request of an Anthropic run carries the prompt cache's markers (never more
# than four) and begins with the request before it, and the kept conversation has none; what a
# vendor read from its cache is the usage events' `cached`, in three vendors' shapes, counted in the
# tokens and the budget as any other; OpenAI's and Gemini's requests don't change.
check runs.cache --timeout 600 -- bash "$C/runs.sh" cache
# The required Rust tests for OpenAI's and Gemini's caches (they run in 00.rust.test): old
# screenshots leave in batches and the newest three never; on each wire a run's every request begins
# with the one before it until a batch leaves, and an older screenshot is a blank PNG or words; an
# OpenAI computer output's copy of the screen before it is one of the request's screenshots; and a
# run names its cache.
check runs.cache-vendors-tests-required -- bash "$C0/require-rust-tests.sh" \
  old_screenshots_leave_in_batches_and_the_newest_three_never \
  a_request_is_counted_without_its_screenshots_then_written_with_them \
  each_request_begins_with_the_one_before_until_a_batch_of_old_screenshots_leaves \
  functions_results_are_their_outputs_and_old_screens_are_left_out \
  functions_results_are_their_text_and_old_screens_are_left_out \
  a_kept_conversation_is_sent_again_after_a_restart \
  a_screen_shown_again_is_one_of_the_request_s_screenshots a_run_names_its_cache
# OpenAI's and Gemini's own caches read a request's beginning, so a desktop run's every request on
# those wires begins with the one before it but where a batch of eight old screenshots left; none
# holds more than ten; OpenAI's carry the run's cache key.
check runs.cache-vendors --timeout 600 -- bash "$C/runs.sh" cache-vendors
# The required Rust tests for the cache past the clearing of old screenshots (they run in
# 00.rust.test): a Messages API request leaves its old screenshots out in batches of sixteen, with
# the thinking of the answers before each batch, and each request between two batches begins with
# the one before it; one with few screenshots or none is sent as it is; and a resumed run that held
# a screenshot goes on without its thinking.
check runs.cache-batches-tests-required -- bash "$C0/require-rust-tests.sh" \
  a_messages_request_leaves_old_screenshots_and_the_thinking_before_them_out_in_batches \
  a_messages_request_with_few_screenshots_or_none_is_sent_as_it_is \
  a_resumed_run_that_held_a_screenshot_goes_on_without_its_thinking
# Anthropic's own clearing of old screenshots changed the prompt at most turns, so the runner leaves
# them out itself: an Anthropic desktop run's every request begins with the one before it but where
# a batch of sixteen old screenshots left, at most once in sixteen turns, with the thinking of the
# answers before it (Claude refuses an edited history that sends it back); none holds more than
# eighteen; no beta, no clearing asked.
check runs.cache-batches --timeout 600 -- bash "$C/runs.sh" cache-batches
check runs.stop --timeout 600 -- bash "$C/runs.sh" stop
check runs.stopjob --timeout 600 -- bash "$C/runs.sh" stopjob
check runs.answer --timeout 600 -- bash "$C/runs.sh" answer
check runs.steps --timeout 600 -- bash "$C/runs.sh" steps
check runs.chat --timeout 600 -- bash "$C/runs.sh" chat
# Skills in a chat: a plain task is told its person's skills and picks one in a chat. The required
# Rust tests: the runner lists them and answers use_skill itself; the edge tells a run those its
# owner may use on its targets (their own and their roles', not every one an admin sees), answers
# use_skill with the instructions once every input is there, and names the skill in a `skill` event.
# Black-box in --dev: the model asks for the input its first call lacked, picks the skill with the
# person's reply, and the vendor's next request carries the instructions.
check runs.skill-tests-required -- bash "$C0/require-rust-tests.sh" \
  a_run_told_of_skills_lists_them_and_answers_use_skill_itself a_run_picks_a_skill_in_a_chat_and_its_events_name_it \
  a_chat_is_told_the_owner_s_skills_not_every_one_an_admin_sees
check runs.skill --timeout 600 -- bash "$C/runs.sh" skill
# A model that answers a plain task in words; its person ends the run done with the answer
# (run_done), its summary, once.
check runs.done --timeout 600 -- bash "$C/runs.sh" done
check runs.sandbox --timeout 300 -- bash "$C/runs.sh" sandbox

# The required Rust tests for a take-over of a run's session (they run in 00.rust.test): the lease
# operation in the contract, a person's own agents' sessions alone; a run's events say each change
# of its session's lease. Its e2e tests are app-runs-lease.spec.ts and app-runs-lease-a11y.spec.ts.
check runs.lease-tests-required -- bash "$C0/require-rust-tests.sh" \
  the_lease_operation_is_the_person_s_own_agents_sessions a_run_s_events_say_who_acts_on_its_session

# Black-box in --dev: a take-over in the middle of a run. A person watching the run's desktop takes
# it over through agent_session_lease while the model thinks; the runner's act is refused and
# reaches nothing; after the hand-back the model is told, with the screen, and the run goes on to
# done.
check runs.lease --timeout 600 -- bash "$C/runs.sh" lease

# A take-over and hand-back between the model's turns. The runner's next act, its step from before
# the lease changed, is refused before anything runs; the model hears it with the screen now, and
# its act sent again runs once.
check runs.lease-between --timeout 600 -- bash "$C/runs.sh" lease-between

# The Messages API takes text alone in an errored tool_result, and the fake vendor refuses what it
# refuses. On the scene desktop, whose picture the check changes while the model thinks, the run's
# act isn't run (a stale screen), and its request says so in words with the screen now after the
# results; its act sent again runs once. And a restart of salsa serve while a desktop run's act
# runs: the cut calls are answered the same way. The unit tests run the whole loop against a
# scripted edge through each place it answers a call with an error, on every wire.
check runs.error-screens-tests-required -- bash "$C0/require-rust-tests.sh" \
  no_messages_request_holds_an_errored_result_with_a_screenshot \
  the_other_wires_requests_hold_the_screen_of_a_call_that_didn_t_run \
  the_screen_of_a_call_that_didn_t_run_follows_the_turn_s_results \
  a_run_whose_calls_often_don_t_run_still_begins_each_request_with_the_one_before
check runs.stale --timeout 600 -- bash "$C/runs.sh" stale
check runs.cut-act --timeout 600 -- bash "$C/runs.sh" cut-act

# One run over an SSH host and a desktop, a session on each. The required Rust tests: the runner's
# tools name the targets; the API's targets, each one the person may use, and the run's principal on
# them alone. Black-box in --dev: the model reads a code on the test sshd (tagged prod: its command
# waits for a confirmation, the act on the desktop doesn't) and types it on the fake desktop, a
# person takes the desktop over and hands it back, and both sessions are recorded. Its e2e test is
# app-runs-several.spec.ts.
check runs.several-tests-required -- bash "$C0/require-rust-tests.sh" \
  a_run_over_several_targets_has_tools_that_name_them a_service_principal_runs_agents_of_its_own
check runs.several --timeout 600 -- bash "$C/runs.sh" several

# A wait in a run over an SSH host and a desktop. The required Rust tests: wait_for in such a run's
# tools, naming the target it checks; the edge's wait of it. Black-box in --dev: the model waits on
# the test sshd while the fake desktop is the run's too; the run sleeps with no session on either,
# across a restart of salsa serve, and when the file comes both sessions open again and it goes on
# on each. Checks every 2 s and a restart.
check runs.several-wait-tests-required -- bash "$C0/require-rust-tests.sh" \
  a_run_over_several_targets_has_tools_that_name_them a_wait_over_several_targets_names_the_one_it_checks
check runs.several-wait --timeout 600 -- bash "$C/runs.sh" several-wait

# The required Rust tests for a run's request for a person (they run in 00.rust.test): the runner's
# ask_person, its input and what the model hears of how its request ended; a turn's calls after the
# ask not run; a run's request for a person said as a step, and its expiry. Its e2e test is
# app-runs-request-human.spec.ts.
check runs.ask-tests-required -- bash "$C0/require-rust-tests.sh" \
  a_run_s_model_asks_for_a_person_and_hears_how_it_ended a_run_s_request_for_a_person_says_how_it_ended \
  a_turn_s_calls_after_its_ask_for_a_person_don_t_run

# Black-box in --dev: a run's model asks for a person (ask_person). The request, its markup as it
# was, is a step; a watching person takes over, types and hands back; the model hears it, with the
# screen, and the run goes on to done.
check runs.ask --timeout 600 -- bash "$C/runs.sh" ask
# The same run's other end: a second run's request runs out with no one there: the session is the
# agent's again, and the model hears that no one came; its turn's calls run in the model's order (a
# key before the ask pressed first, a click after it not). It waits out request_human's least wait,
# 10 s, so it is deep (tools/checks/gates.toml): main's run of every check has it.
check runs.ask-expiry --timeout 600 -- bash "$C/runs.sh" ask-expiry

# The required Rust tests for a terminal run's ask (they run in 00.rust.test): a terminal run's ask
# gives the person a terminal of their own, and the model hears it in a terminal's words, with its
# screen; the terminal's step names its watch id. Its e2e test is app-runs-terminal-ask.spec.ts.
check runs.ask-terminal-tests-required -- bash "$C0/require-rust-tests.sh" \
  a_terminal_run_s_ask_gives_the_person_a_terminal a_terminal_opened_for_a_person_says_where_to_watch_it

# Black-box in --dev on the test sshd: a terminal run's model asks for a person. The runner opens a
# terminal for them (its step names the watch id); the request, its markup as it was, is a step; a
# person watching the terminal takes it over, runs a command and hands back; the model hears it with
# the terminal's screen as text, the call after the ask isn't run, and the run goes on (its next ask
# uses the same terminal).
check runs.ask-terminal --timeout 600 -- bash "$C/runs.sh" ask-terminal
# Its other end: a terminal run's request runs out with no one there; the model hears that no one
# came, with the screen, and its next command runs. It waits out request_human's 10 s, so it is deep
# (tools/checks/gates.toml).
check runs.ask-terminal-expiry --timeout 600 -- bash "$C/runs.sh" ask-terminal-expiry

# A program that needs a terminal, black-box in --dev on the test sshd: the model starts it, answers
# its question, isn't let type a password the person never said, and asks for them; they type it in
# that same terminal, and the model is told that what it showed meanwhile is kept from it.
check runs.terminal-program --timeout 600 -- bash "$C/runs.sh" terminal-program

# Long tasks' required Rust tests (they run in 00.rust.test): the edge's hold of a run's wait
# (asleep, checked, woken, written to, run out, kept and read back), runs kept in the store and gone
# on after a restart, the runner's wait_for, its kept conversation without screenshots and a turn a
# restart cut, and the store's rows. Its e2e test is app-runs-wait.spec.ts.
check runs.wait-tests-required -- bash "$C0/require-rust-tests.sh" \
  a_run_s_wait_sleeps_until_it_is_woken_written_to_or_runs_out runs_are_kept_and_go_on_after_a_restart \
  a_run_waits_for_a_change_and_is_kept_without_its_screenshots a_run_is_kept_with_its_events_and_its_conversation

# Long tasks, black-box in --dev on the test sshd: a terminal run waits for a file across a restart
# of salsa serve and goes on when it comes; a sleeping run is woken and written to, each its model's
# next turn, and stopped at once. Three waits checking every 2 s, so it is deep
# (tools/checks/gates.toml).
check runs.wait --timeout 600 -- bash "$C/runs.sh" wait
# A wait whose check's command policy holds (a target tagged prod) ends at its first check, and
# leaves no approval in the person's Inbox.
check runs.wait-held --timeout 300 -- bash "$C/runs.sh" wait-held
# A desktop run's wait for its screen to change, on a scene desktop: its checks share one session
# and see no change until the scene draws, then it wakes.
check runs.wait-screen --timeout 300 -- bash "$C/runs.sh" wait-screen
# The same wait watching a part of the screen: a change elsewhere (a clock's) leaves it asleep.
check runs.wait-region --timeout 300 -- bash "$C/runs.sh" wait-region
# A wait that loads its page again before each look (wait_for's press): what came before its first
# check wakes it there, and what comes later wakes it then.
check runs.wait-press --timeout 300 -- bash "$C/runs.sh" wait-press
# A run whose desktop goes away for some seconds waits for it, rather than ask the model each turn.
check runs.away --timeout 300 -- bash "$C/runs.sh" away

# The required Rust tests for a provider's passing trouble (they run in 00.rust.test): the edge asks
# its provider again after a 429, a 529 and a dropped connection, the run `retrying` and saying so,
# fails it past the limit or at a 401; and which statuses and retry-afters are passing trouble.
check runs.provider-trouble-tests-required -- bash "$C0/require-rust-tests.sh" \
  a_provider_s_passing_trouble_is_asked_again_and_said which_trouble_a_provider_is_asked_again_after

# A provider's passing trouble, black-box in --dev on the test sshd with the fake vendor: a 429 and
# a 529 waited out to done, a stop while it waits, a restart while it waits, a 401.
check runs.provider-trouble --timeout 300 -- bash "$C/runs.sh" provider-trouble
# The limit run out: [limits] run_provider_wait_s's least is 10 s, so it is deep
# (tools/checks/gates.toml).
check runs.provider-limit --timeout 300 -- bash "$C/runs.sh" provider-limit

# The notifications' required Rust tests (they run in 00.rust.test): what each of a run's events
# notifies of, what a run resumed after a restart says again and is no news, the follower over a run
# read back from the store, the edge's stop said as no step of a run (else a request asked again
# after the restart is news), and sending (a person's own browsers, the kinds they chose).
check notify.tests-required -- bash "$C0/require-rust-tests.sh" \
  what_each_event_notifies_of what_a_resumed_run_says_again_isn_t_news \
  the_edge_s_shutdown_is_no_step_of_a_run \
  a_resumed_run_doesn_t_notify_again_of_what_it_waited_for \
  a_wait_said_again_after_a_restart_counts_from_before_it a_resumed_run_waits_since_before_the_restart \
  a_person_s_browsers_get_the_kinds_they_chose_and_a_gone_one_is_forgotten \
  a_person_with_no_browser_subscribed_is_mailed_and_one_with_a_browser_isn_t \
  a_mail_goes_over_starttls_and_signs_in_inside_it a_mail_server_without_tls_hears_no_password \
  the_app_s_mail_server_is_set_tested_and_mails_with_no_restart \
  the_mail_server_is_put_by_tag_and_its_password_goes_nowhere_new the_mail_password_is_kept_apart \
  a_mail_host_is_a_name_dns_can_carry
# The notifications, black-box in --dev on the test sshd, with the harness's push service as the
# person's browser (a subscription of its own, whose messages it reads): three runs wait for their
# person, one for a reply, one for a held command's confirmation, one with a request for a person,
# each a note; salsa serve restarts, each resumed run says what it waits for again, and no note is
# sent for that, and it waits since before the restart; the next question and each run's end are.
check notify.restart --timeout 300 -- bash "$C/runs.sh" notify-restart
# A held command over a restart, black-box with sshd: it never ran and the model hears so; when the
# edge alone dies it is held again by itself. No approval from before runs anything after.
check runs.held-restart --timeout 300 -- bash "$C/runs.sh" held-restart
# Held actions that nobody confirmed in time, black-box with sshd and the scene desktop: each run
# stays put, asks its model nothing and says until when; the lapsed confirmation can't be used; asked
# again, the action is held under a new one and runs once confirmed, but for a screen that changed,
# which the model sees first; a restart of salsa serve leaves it lapsed; and past [limits]
# run_unanswered_s a run ends failed. It waits out confirm_ttl_s's least, 10 s, and that limit, so
# it is deep (tools/checks/gates.toml).
check runs.held-lapse --timeout 300 -- bash "$C/runs.sh" held-lapse
# Notifications by e-mail, black-box in login mode with the test IdP and sshd, the harness's mail
# server stand-in as [smtp] and its push service as bob's browser: alice, with no browser
# subscribed, is e-mailed her held run's confirmation link (and its end); bob, with one, is pushed
# and not mailed.
check notify.mail --timeout 300 -- bash "$C/mail.sh"
# The mail server set in the app, as notify.mail with no [smtp]: dave, the admin, sets the mail
# server through the app's API; its test mail says why STARTTLS to the stand-in fails, then reaches
# him over plain SMTP; a user's password is in the vault and in no answer, store or log; alice's
# held run is then mailed through it, with no restart.
check notify.mail.app --timeout 300 -- bash "$C/mail.sh" app

# The Inbox's required Rust tests (they run in 00.rust.test): a person's confirmations and their
# agents' sessions through the contract, theirs alone. Its e2e tests are app-inbox.spec.ts,
# app-inbox-login.spec.ts, app-inbox-keyboard.spec.ts and app-inbox-a11y.spec.ts.
check confirms.tests-required -- bash "$C0/require-rust-tests.sh" \
  a_person_reads_and_decides_their_agents_confirmations a_person_lists_their_own_agents_sessions

# A person's agents and confirmations in the app, black-box: in login mode, alice's agent's session
# listed as hers and not bob's; a held command's link the app's; its confirmation read and decided
# through /api/v1/me/approvals as alice's alone (bob 404, a token 401, cross-site 403), the agent's
# call run once after the confirm and refused after a decline, a second decision 412, each audited
# as alice; in --dev on a fake desktop tagged prod, a held click's confirmation with its screen,
# approval_screen its PNG byte for byte until the act ran.
check confirms.api --timeout 600 -- bash "$C/confirms.sh" login
check confirms.screen --timeout 300 -- bash "$C/confirms.sh" screen

# The invitations' required Rust tests (they run in 00.rust.test); their e2e tests are
# app-invite.spec.ts and app-invite-a11y.spec.ts.
check invites.tests-required -- bash "$C0/require-rust-tests.sh" \
  an_invitation_makes_a_local_account_once_with_its_roles an_invitation_is_withdrawn_or_expires_before_it_is_used \
  an_admin_grants_roles_to_an_email_before_its_first_sign_in an_admin_invites_a_person_who_signs_in_with_a_new_passkey \
  a_withdrawn_invitation_is_refused an_admin_grants_a_role_to_an_email_before_its_first_sign_in dev_mode_makes_no_invitation \
  an_invitation_is_blocked_while_its_email_is_taken_or_its_author_is_no_admin \
  a_blocked_invitation_is_refused_before_a_passkey_and_listed_so

# Invitations, black-box in login mode with Dex: an invitation made by an admin with its link,
# listed, and refused to anyone else, too large, malformed or for a taken email; its link's start
# with a passkey's options, an unknown code and a bad finish refused; withdrawn by its tag, its link
# refused after; its code in no log line and not in the store; a role granted to an email before its
# first sign-in held at it; an invitation whose email signed in since, or whose admin was revoked,
# refused at start and listed as blocked, refusals naming the person. (56.admin.refused reads every
# /admin/ operation from the contract, these four among them.)
check invites.api --timeout 600 -- bash "$C/invites.sh"

# The size budgets (53.bundle, the app's; 52.bundle, the packages' and the page's WebAssembly) run
# before a merge, for a change to anything their bundles are built from; what times something is
# still main's alone. (A check after a measure is main's too, so this is before them.)
check budgets.land --timeout 120 -- python3 -I "$C/budgets.py"

# `just bundle-size` (web/scripts/bundle-size.mjs): the app's bundles against 53.bundle's limits, read
# from its gate, NEAR under 2% of one; what each budget counts (the entry's chunks, every chunk, the
# style sheets) and their largest modules from the bundle's graph, a package's dist file opened into
# its sources, and a module that is in two chunks; refused when web/dist/app isn't that build.
# (On the build as it is: checks/bundle-room's `size`.)
check bundle-size.unit --timeout 60 -- node --test "$REPO_ROOT/web/scripts/bundle-size.test.mjs"

# The fake provider's transcripts (transcript.py, the one builder the runs' checks, the e2e helpers,
# the harness and the lab's walk share): its steps, and the runner's tool names it writes.
check transcript.unit --timeout 60 -- python3 -I -m unittest discover -s "$C" -p 'test_*.py'

# Agents in the app: a run's stop, from the request to its answer (the run ended, its approvals withdrawn,
# its session closed, its runner killed), 12 times while the model thinks.
measure runs-stop --timeout 900 -- bash "$C/runs.sh" stop-measure
metric runs-stop stop_p99 .p99 le 2000 ms "gate 22's 2 s, for a run's stop. Expected about 20"
metric runs-stop stop_samples .samples ge 12 stops "the stops measured"

# The same while the run's command runs on the test sshd: the answer comes once the command's
# process group is stopped on the target (TERM, as a kill's).
measure runs-stopjob --timeout 900 -- bash "$C/runs.sh" stopjob-measure
metric runs-stopjob stopjob_p99 .p99 le 2000 ms "gate 22's 2 s, for the stop of a run with a command running. Expected about 150"
metric runs-stopjob stopjob_samples .samples ge 12 stops "the stops measured"

# The quick start as a service of the person's own systemd, by a stand-in for systemctl: none unless
# SALSA_SERVICE=on asks for it, or where no systemd answers; a later run updates it, opens it to a
# name and takes it back; a run that fails leaves it running; SALSA_SERVICE=off takes it away.
check quick-start.service --timeout 180 -- bash "$C/quick-start-service.sh"

# The quick start (README.md): its one command and four steps, followed as written by
# app-quick-start.spec.ts five times, on the reference machine with the build warm (the command's
# files made before the clock starts) and the browser's steps typed by Playwright. From the
# command's start to the first-run link it prints, and to the first session's first picture.
measure quick-start --timeout 900 -- bash "$C/quick-start-measure.sh"
metric quick-start link_p50 .link_ms.p50 le 3000 ms "the download, the certificate and salsa serve's start, within 3 s of the command. Expected about 800 (the 2026-11-28 build: 0.7-0.85 s; 1.6 s on a fresh lab machine, downloading from S3)"
metric quick-start picture_p50 .picture_ms.p50 le 6000 ms "the command to a first session's first picture, the person's reading and typing aside, within 6 s. Expected about 1800 (the 2026-11-28 build: 1.5-1.9 s)"
metric quick-start runs .link_ms.n ge 5 runs "the runs measured"

# Five thousand targets: the first page of GET /api/v1/targets (alice, able to use 3,000 of them)
# and of GET /api/v1/admin/targets (carol, an admin), each with no filter, with `q` and with `kind`,
# 20 times each on a seeded instance (`salsa-dev seed`). The store reads a page and one row,
# whatever the inventory's size.
measure targets-page --timeout 600 -- bash "$C/targets-measure.sh"
metric targets-page targets_p50 .targets.p50 le 10 ms "alice's first page of 3,000. Expected about 0.6 (2026-12-07, at a load of 14)"
metric targets-page targets_q_p50 .targets_q.p50 le 10 ms "alice's search for one of 3,000. Expected about 0.5 (2026-12-07, at a load of 14)"
metric targets-page targets_kind_p50 .targets_kind.p50 le 10 ms "alice's first page of rdp targets. Expected about 0.9 (2026-12-07, at a load of 14)"
metric targets-page admin_p50 .admin.p50 le 10 ms "the admin's first page of 5,000. Expected about 1.3 (2026-12-07, at a load of 14)"
metric targets-page admin_q_p50 .admin_q.p50 le 10 ms "the admin's search for one of 5,000. Expected about 0.7 (2026-12-07, at a load of 14)"
metric targets-page admin_kind_p50 .admin_kind.p50 le 10 ms "the admin's first page of rdp targets. Expected about 1.4 (2026-12-07, at a load of 14)"
metric targets-page samples .targets.samples ge 20 requests "the requests timed of each"

# Fifty thousand recordings and 300,000 by agent runs, each a run of its own: the first page of GET
# /api/v1/recordings (carol, an admin, who reads every one), with no filter, with `q` (a target's
# name, a person's email) and with `target`, 20 times each on a seeded instance (`salsa-dev seed
# --recordings --run-recordings`). The store reads a page and one row (a search, the names that hold
# it, which are people, machines and clients but no run, and their recordings), and no recording's
# file is opened, whatever the index's size.
measure recordings-page --timeout 600 -- bash "$C/recordings-measure.sh"
metric recordings-page page_p50 .page.p50 le 10 ms "the admin's first page of 350,000. Expected about 0.6 (2026-12-12, with the machine to itself)"
metric recordings-page q_p50 .q.p50 le 10 ms "the admin's search for one target's 70 of 350,000, 60 of them by runs: read from the names that hold it and those names' recordings, not by a walk of every recording (the walk took about 13 at 50,000), and the names are people, machines and clients, not a name for each run (reading one for each took about 11 at 300,000). Expected about 1.4 (2026-12-12, with the machine to itself)"
metric recordings-page who_p50 .who.p50 le 10 ms "the admin's search for one person's 100 and their runs' 600 of 350,000, by their email: read from the people whose email holds it and their recordings. Expected about 1.3 (2026-12-12, with the machine to itself)"
metric recordings-page target_p50 .target.p50 le 10 ms "the admin's first page of one target's 70. Expected about 0.7 (2026-12-12, with the machine to itself)"
metric recordings-page samples .page.samples ge 20 requests "the requests timed of each"

# Two million audit entries: the first page of GET /api/v1/audit (carol, an admin) with each filter
# alone and two together, 20 times each on a log seeded by `salsa-dev seed --audit 2000000`. Each
# reads its page from an index of the log's keys, whatever the log's size.
measure audit-page --timeout 900 -- bash "$C/audit-measure.sh"
metric audit-page subject_p50 .subject.p50 le 10 ms "a session's two entries. Expected about 0.4 (2026-12-10, at a load of 3 to 5)"
metric audit-page actor_p50 .actor.p50 le 10 ms "an actor's ten, spread through the log. Expected about 0.5 (2026-12-10, at a load of 3 to 5)"
metric audit-page action_p50 .action.p50 le 10 ms "the newest 50 of an action's million. Expected about 0.65 (2026-12-10, at a load of 3 to 5)"
metric audit-page family_p50 .family.p50 le 10 ms "the newest 50 of a family's 1.33 million. Expected about 0.65 (2026-12-10, at a load of 3 to 5)"
metric audit-page since_p50 .since.p50 le 10 ms "the newest 50 since the log's middle. Expected about 0.7 (2026-12-10, at a load of 3 to 5)"
metric audit-page until_p50 .until.p50 le 10 ms "the newest 50 before the log's middle. Expected about 0.7 (2026-12-10, at a load of 3 to 5)"
metric audit-page actor_action_p50 .actor_action.p50 le 10 ms "the actor's ten with the action's million. Expected about 0.5 (2026-12-10, at a load of 3 to 5)"
metric audit-page upgraded_p50 .upgraded.p50 le 10 ms "the actor's ten with the action's million, once a store from before the keys has them. Expected about 0.55 (2026-12-10, at a load of 3 to 5)"
# The start is measured without the backup of the store that it keeps before the store moves: the
# owner decided on 2026-12-30 that this safety copy may take a first start past 1,000 ms, and that the
# limit stays for all the rest of it. The copy's time is written out beside it with no limit
# (`gt 0`: it was made and timed).
metric audit-page upgrade_start_ms .upgrade.start_ms le 1000 ms "a start on two million entries from before the keys, which it fills once it serves, as soon as the usual start (.upgrade.usual_start_ms: 40 to 60), without the backup it keeps first. Expected about 45 (2026-12-10, at a load of 3 to 5)"
metric audit-page upgrade_copy_ms .upgrade.copy_ms gt 0 ms "the backup of that store, 1.25 GB, kept before it moves: no limit. 1,100 to 2,600 with the whole of the start (2026-12-30, at a load of 5 to 7)"
metric audit-page fill_ms .upgrade.fill_ms le 120000 ms "two million entries' keys filled while the server serves; the filters read the text until then. Expected about 23000 (2026-12-10, at a load of 3 to 5: 23 to 39 s)"
metric audit-page samples .subject.samples ge 20 requests "the requests timed of each"
