#!/usr/bin/env python3
"""The OpenAPI checks: of the session and job operations, the file routes, the sudo fields and
`permission_denied`, a desktop session's observe and act, embed tickets, the operations under the
product conventions (their errors are RFC 9457 problem details (`application/problem+json`), each
names its own security (the `session` scheme is a browser's sign-in cookie, and --dev's browser sends
no credentials), and the list takes a cursor), and the admin operations under /admin/: the
inventory's targets and the vault's secrets, whose edits take If-Match or If-None-Match: *. Run with
`python3 -I`.

    openapi.py validate DOC
        DOC is valid OpenAPI 3.1 and follows the API's conventions; its description
        lists every error code and every operation under the conventions, and every member of what
        those operations take and answer has a description.

    openapi.py live DOC STATE_DIR LIMITED_STATE_DIR
        Checks DOC against the live `salsa serve --dev` whose state directory is STATE_DIR (its
        dev-agent.json and tls/cert.pem; each request's DPoP headers come from `salsa-dev agent
        headers`), set up by openapi.sh: the test sshd allows 3
        sessions per connection, and the targets are dev-ssh (max_sessions 3), dev-ssh-misconf
        (max_sessions 5, more than the sshd allows), dev-ssh-badpin (a wrong host-key pin) and
        closed-port, and dev-vnc, an x11vnc testenv at 1024 x 768; [embed]
        names the dev principal. It checks that:
        - the served document equals DOC;
        - of a corpus of request bodies, the server accepts exactly those that the operation's
          request schema accepts;
        - every documented operation is routed, and every other method and path is 404;
        - every response, from those requests and from real flows (sessions, jobs, a tty job's
          screen, a queued job, files read and written in a temporary directory, a desktop
          session's observe and act, embed tickets, and the errors), has a status its operation documents, a body its schema accepts, and the
          error code that its status stands for;
        - each operation returned every status it documents, except 500;
        - on the server of LIMITED_STATE_DIR, a second `salsa serve --dev` whose dev
          agent may make one call a minute (openapi.sh's [limits] calls_per_minute = 1), every
          operation answers 429 rate_limited once that call is made, with a Retry-After of whole
          seconds that ends the message as `retry after S s`.

It prints every problem it finds, and exits 1 if there were any.
"""

import hashlib
import http.client
import json
import os
import re
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.parse
from pathlib import Path

from jsonschema import Draft202012Validator
from jsonschema.exceptions import SchemaError
from openapi_spec_validator import OpenAPIV31SpecValidator
from openapi_spec_validator import validate as validate_spec
from referencing import Registry
from referencing.jsonschema import DRAFT202012

DOC_URI = "urn:salsa:openapi"
METHODS = ("get", "post", "put", "patch", "delete")
H0 = "sh-000000000000000000000000"
J0 = "j-000000000000000000000000"
U0 = "u-000000000000000000000000"
S0 = "s-000000000000000000000000"
# A P-256 public key (the curve's generator, a point on it) for embed tickets' bodies.
JWK = {"kty": "EC", "crv": "P-256", "x": "axfR8uEsQkf4vOblY6RA8ncDfYEt6zOg9KE5RdiYwpY",
       "y": "T-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU"}

# (method, path) -> (operationId, the statuses it documents), with shell_run's 404 for an unknown
# sudo_secret_ref, and a 429 on every operation (the calls budget applies to every authenticated
# request).
OPERATIONS = {
    ("post", "/sessions"): ("session_open", {200, 201, 400, 401, 403, 404, 409, 413, 429, 500, 502, 503}),
    ("get", "/sessions"): ("session_list", {200, 401, 403, 429, 500}),
    ("delete", "/sessions/{handle}"): ("session_close", {204, 401, 403, 410, 429, 500}),
    ("post", "/sessions/{handle}/jobs"): ("shell_run", {201, 400, 401, 403, 404, 410, 413, 429, 500, 503}),
    ("post", "/sessions/{handle}/jobs/{job}"): (
        "shell_write",
        {200, 400, 401, 403, 404, 409, 410, 413, 429, 500, 503},
    ),
    ("get", "/openapi.json"): ("get_openapi", {200, 401, 403, 429, 500}),
    ("post", "/sessions/{handle}/fs/read"): ("fs_read", {200, 400, 401, 403, 404, 409, 410, 413, 429, 500, 503}),
    ("post", "/sessions/{handle}/fs/write"): ("fs_write", {200, 400, 401, 403, 404, 409, 410, 413, 429, 500, 503}),
    # A desktop session's two operations.
    ("post", "/sessions/{handle}/observe"): ("observe", {200, 400, 401, 403, 410, 413, 429, 500}),
    ("post", "/sessions/{handle}/act"): ("act", {200, 400, 401, 403, 410, 413, 429, 500}),
    # MCP's wait_event (its lease form) and request_human.
    ("post", "/sessions/{handle}/wait"): ("wait_event", {200, 400, 401, 403, 410, 413, 429, 500}),
    ("post", "/sessions/{handle}/request-human"): ("request_human", {200, 400, 401, 403, 410, 413, 429, 500}),
    # MCP's annotate.
    ("post", "/sessions/{handle}/annotate"): ("annotate", {200, 400, 401, 403, 410, 413, 429, 500}),
    # Agents' sandbox targets.
    ("post", "/targets"): ("target_register", {200, 201, 400, 401, 403, 409, 413, 429, 500}),
    ("delete", "/targets/{name}"): ("target_remove", {204, 401, 403, 404, 429, 500}),
    # A ticket for an embedder's backend.
    ("post", "/embed/tickets"): ("embed_ticket", {200, 400, 401, 403, 404, 413, 429, 500}),
    # The events stream an embedder's backend follows.
    ("get", "/embed/events"): ("embed_events", {200, 400, 401, 403, 404, 429, 500}),
    # A playback grant, for a host's page to read one recording.
    ("post", "/embed/playback"): ("embed_playback", {200, 400, 401, 403, 404, 413, 429, 500}),
    # A file grant, for a host's page to move one embed terminal's files.
    ("post", "/embed/files"): ("embed_files", {200, 400, 401, 403, 404, 413, 429, 500}),
    # The operations under the product conventions (PROBLEM, below).
    ("get", "/me"): ("me", {200, 400, 401, 403, 429, 500}),
    ("get", "/targets"): ("target_list", {200, 400, 401, 403, 429, 500}),
    ("get", "/targets/{name}"): ("target_get", {200, 400, 401, 403, 404, 429, 500}),
    ("post", "/launches"): ("launch_create", {200, 400, 401, 403, 404, 413, 500, 503}),
    ("post", "/tickets"): ("ticket_redeem", {200, 400, 401, 403, 413, 500}),
    # The admin operations, under the product conventions too.
    ("get", "/admin/targets"): ("admin_target_list", {200, 400, 401, 403, 429, 500}),
    ("get", "/admin/targets/{name}"): ("admin_target_get", {200, 400, 401, 403, 404, 429, 500}),
    ("put", "/admin/targets/{name}"): ("admin_target_put", {200, 201, 400, 401, 403, 404, 412, 413, 428, 429, 500}),
    ("delete", "/admin/targets/{name}"): ("admin_target_delete", {204, 400, 401, 403, 404, 412, 428, 429, 500}),
    # A client target's enrolment code.
    ("post", "/admin/targets/{name}/client/code"): ("admin_target_client_code", {201, 400, 401, 403, 404, 429, 500}),
    ("get", "/admin/secrets"): ("admin_secret_list", {200, 400, 401, 403, 429, 500}),
    ("put", "/admin/secrets/{name}"): ("admin_secret_put", {200, 201, 400, 401, 403, 404, 412, 413, 428, 429, 500}),
    ("delete", "/admin/secrets/{name}"): ("admin_secret_delete", {204, 400, 401, 403, 404, 412, 428, 429, 500}),
    # A person's preferences, under the product conventions too.
    ("get", "/me/preferences"): ("preferences_get", {200, 400, 401, 403, 429, 500}),
    ("put", "/me/preferences"): ("preferences_put", {200, 400, 401, 403, 412, 413, 428, 429, 500}),
    # The targets a person opened last (a browser's sign-in alone, so no 429).
    ("get", "/me/recent-targets"): ("recent_target_list", {200, 400, 401, 403, 500}),
    # A person's own passkeys (a browser's sign-in alone, so no 429), and the users and roles an
    # admin manages.
    ("get", "/me/passkeys"): ("passkey_list", {200, 400, 401, 403, 500}),
    ("post", "/me/passkeys/registrations"): ("passkey_registration_start", {200, 400, 401, 403, 500, 503}),
    ("post", "/me/passkeys"): ("passkey_create", {201, 400, 401, 403, 413, 500}),
    ("delete", "/me/passkeys/{id}"): ("passkey_delete", {204, 400, 401, 403, 404, 412, 428, 500}),
    ("get", "/admin/users"): ("admin_user_list", {200, 400, 401, 403, 429, 500}),
    ("get", "/admin/users/{id}"): ("admin_user_get", {200, 400, 401, 403, 404, 429, 500}),
    ("put", "/admin/users/{id}"): ("admin_user_put", {200, 400, 401, 403, 404, 412, 413, 428, 429, 500}),
    # Admin roles: removing a user, which answers the targets it couldn't stop their agents' jobs on.
    ("delete", "/admin/users/{id}"): ("admin_user_delete", {200, 400, 401, 403, 404, 412, 428, 429, 500}),
    ("get", "/admin/roles"): ("admin_role_list", {200, 400, 401, 403, 429, 500}),
    # The recordings, read by their own principal, an admin or an auditor.
    ("get", "/recordings"): ("recording_list", {200, 400, 401, 403, 429, 500}),
    # 503 for a recording on another node, which is away.
    ("get", "/recordings/{id}"): ("recording_get", {200, 400, 401, 403, 404, 429, 500, 503}),
    ("get", "/recordings/{id}/cast"): ("recording_cast", {200, 400, 401, 403, 404, 409, 429, 500, 503}),
    ("get", "/recordings/{id}/records"): ("recording_records", {200, 400, 401, 403, 404, 409, 429, 500, 503}),
    ("get", "/recordings/{id}/lines"): ("recording_lines", {200, 400, 401, 403, 404, 409, 429, 500, 503}),
    # Item 73: a desktop recording's video, by ranges.
    ("get", "/recordings/{id}/video"): ("recording_video", {200, 206, 400, 401, 403, 404, 409, 429, 500, 503}),
    # A desktop recording's display checkpoint at a time.
    ("get", "/recordings/{id}/checkpoint"): ("recording_checkpoint", {200, 400, 401, 403, 404, 409, 429, 500, 503}),
    # A recording's trajectory, and an image it names.
    ("get", "/recordings/{id}/trajectory"): ("recording_trajectory", {200, 400, 401, 403, 404, 409, 429, 500, 503}),
    ("get", "/recordings/{id}/image"): ("recording_image", {200, 400, 401, 403, 404, 409, 429, 500, 503}),
    # The live sessions and the audit log, read by an admin or an auditor; an admin's end.
    ("get", "/live-sessions"): ("live_session_list", {200, 400, 401, 403, 429, 500}),
    # A live session's thumbnail, read as the list is.
    ("get", "/live-sessions/{id}/thumbnail"): ("live_session_thumbnail", {200, 400, 401, 403, 404, 429, 500}),
    # A file of a person's own terminal session (a browser's sign-in alone, so no 429).
    ("get", "/live-sessions/{id}/file"): ("session_file_download", {200, 400, 401, 403, 404, 409, 413, 500, 503}),
    ("post", "/live-sessions/{id}/file"): ("session_file_upload", {200, 400, 401, 403, 404, 409, 413, 500, 503}),
    # Its files, folders and transfers of any size, a desktop's too (the same sign-in).
    ("get", "/live-sessions/{id}/files"): ("session_files", {200, 400, 401, 403, 404, 500}),
    ("post", "/live-sessions/{id}/files/{offer}/dismiss"): ("session_files_dismiss", {204, 400, 401, 403, 404, 500}),
    ("get", "/live-sessions/{id}/folder"): ("session_folder", {200, 400, 401, 403, 404, 409, 500, 503}),
    ("post", "/live-sessions/{id}/folder"): ("session_folder_create", {200, 400, 401, 403, 404, 409, 413, 500, 503}),
    ("get", "/live-sessions/{id}/transfers"): ("session_transfers", {200, 400, 401, 403, 404, 500}),
    ("post", "/live-sessions/{id}/transfers"): ("session_transfer_create", {201, 400, 401, 403, 404, 409, 412, 413, 500, 503}),
    ("get", "/live-sessions/{id}/transfers/{transfer}"): ("session_transfer", {200, 400, 401, 403, 404, 500}),
    ("post", "/live-sessions/{id}/transfers/{transfer}/cancel"): ("session_transfer_cancel", {204, 400, 401, 403, 404, 500}),
    ("post", "/live-sessions/{id}/transfers/{transfer}/files/{file}"): ("session_transfer_part", {200, 400, 401, 403, 404, 409, 412, 413, 500, 503}),
    ("get", "/live-sessions/{id}/transfers/{transfer}/data"): ("session_transfer_data", {200, 206, 400, 401, 403, 404, 409, 416, 500, 503}),
    ("post", "/live-sessions/{id}/link"): ("session_link_create", {201, 400, 401, 403, 404, 500, 503}),
    ("post", "/live-sessions/{id}/link/close"): ("session_link_close", {204, 400, 401, 403, 404, 500}),
    # A person's own session shared to watch (a browser's sign-in alone, so no 429).
    ("post", "/live-sessions/{id}/share"): ("live_session_share", {204, 400, 401, 403, 404, 500}),
    # A person's Ask about their own desktop's screen (a browser's sign-in alone, so no 429).
    ("get", "/live-sessions/{id}/ask"): ("live_session_ask_get", {200, 400, 401, 403, 404, 500}),
    ("post", "/live-sessions/{id}/ask"): ("live_session_ask", {201, 400, 401, 403, 404, 412, 413, 500}),
    ("post", "/admin/live-sessions/{id}/end"): ("admin_live_session_end", {204, 400, 401, 403, 404, 429, 500}),
    ("get", "/audit"): ("audit_list", {200, 400, 401, 403, 429, 500}),
    ("get", "/audit/export"): ("audit_export", {200, 400, 401, 403, 429, 500}),
    # Agents' access, an admin's: service principals, the policy and the kill switch.
    ("get", "/admin/principals"): ("admin_principal_list", {200, 400, 401, 403, 429, 500}),
    ("get", "/admin/principals/{name}"): ("admin_principal_get", {200, 400, 401, 403, 404, 429, 500}),
    ("get", "/admin/principals/{name}/needs"): ("admin_principal_needs", {200, 400, 401, 403, 404, 429, 500}),
    ("put", "/admin/principals/{name}"): ("admin_principal_put", {200, 201, 400, 401, 403, 404, 412, 413, 428, 429, 500}),
    ("delete", "/admin/principals/{name}"): ("admin_principal_delete", {204, 400, 401, 403, 404, 412, 428, 429, 500}),
    ("get", "/admin/policy"): ("admin_policy_get", {200, 400, 401, 403, 429, 500}),
    ("put", "/admin/policy"): ("admin_policy_put", {200, 400, 401, 403, 412, 413, 428, 429, 500}),
    ("post", "/admin/policy/check"): ("admin_policy_check", {200, 400, 401, 403, 413, 429, 500}),
    # A host's key or certificate, fetched for a pin.
    ("post", "/admin/host-fetch"): ("admin_host_fetch", {200, 400, 401, 403, 413, 429, 500, 503}),
    # Invitations to a local account, and roles granted to an email.
    ("get", "/admin/invitations"): ("admin_invitation_list", {200, 400, 401, 403, 429, 500}),
    ("post", "/admin/invitations"): ("admin_invitation_create", {201, 400, 401, 403, 413, 429, 500}),
    ("delete", "/admin/invitations/{id}"): ("admin_invitation_withdraw", {204, 400, 401, 403, 404, 412, 428, 429, 500}),
    ("post", "/admin/grants"): ("admin_email_grant", {200, 400, 401, 403, 413, 429, 500}),
    ("get", "/admin/kills"): ("admin_kill_list", {200, 400, 401, 403, 429, 500}),
    ("post", "/admin/agents/{id}/kill"): ("admin_agent_kill", {200, 400, 401, 403, 404, 413, 429, 500}),
    ("post", "/admin/agents/{id}/lift"): ("admin_agent_lift", {204, 400, 401, 403, 404, 429, 500}),
    # Hosted clients, every person's connector tokens, the settings.
    ("get", "/admin/clients"): ("admin_client_list", {200, 400, 401, 403, 429, 500}),
    ("put", "/admin/clients/{id}"): ("admin_client_put", {200, 201, 400, 401, 403, 404, 412, 413, 428, 429, 500}),
    ("delete", "/admin/clients/{id}"): ("admin_client_delete", {204, 400, 401, 403, 404, 412, 428, 429, 500}),
    ("get", "/admin/connector-tokens"): ("admin_connector_token_list", {200, 400, 401, 403, 429, 500}),
    ("delete", "/admin/connector-tokens/{id}"): ("admin_connector_token_revoke", {204, 400, 401, 403, 404, 412, 428, 429, 500}),
    ("get", "/admin/settings"): ("admin_settings_get", {200, 400, 401, 403, 429, 500}),
    # A person's own connected apps, connector tokens and kill switch (a browser's sign-in
    # alone, so no 429).
    ("get", "/me/apps"): ("app_list", {200, 400, 401, 403, 500}),
    ("delete", "/me/apps/{id}"): ("app_revoke", {204, 400, 401, 403, 404, 412, 428, 500}),
    ("get", "/me/connector-tokens"): ("connector_token_list", {200, 400, 401, 403, 500}),
    ("post", "/me/connector-tokens"): ("connector_token_create", {201, 400, 401, 403, 413, 500}),
    ("delete", "/me/connector-tokens/{id}"): ("connector_token_revoke", {204, 400, 401, 403, 404, 412, 428, 500}),
    ("post", "/me/agents/{id}/kill"): ("agent_kill", {200, 400, 401, 403, 404, 413, 500}),
    ("post", "/me/agents/{id}/lift"): ("agent_lift", {204, 400, 401, 403, 404, 500}),
    # An app's authorization request, read and decided on the app's consent page (a browser's
    # sign-in alone; 503 for too many codes outstanding).
    ("get", "/me/authorization-requests/{id}"): ("authorization_request_get", {200, 400, 401, 403, 404, 500, 503}),
    ("post", "/me/authorization-requests/{id}"): ("authorization_request_decide", {200, 400, 401, 403, 404, 413, 500, 503}),
    # Agents in the app: LLM providers, an admin's; and a person's agent runs (a browser's sign-in alone, so no
    # 429).
    ("get", "/admin/providers"): ("admin_provider_list", {200, 400, 401, 403, 429, 500}),
    ("put", "/admin/providers/{name}"): ("admin_provider_put", {200, 201, 400, 401, 403, 404, 412, 413, 428, 429, 500}),
    ("delete", "/admin/providers/{name}"): ("admin_provider_delete", {204, 400, 401, 403, 404, 412, 428, 429, 500}),
    ("post", "/admin/providers/{name}/test"): ("admin_provider_test", {200, 400, 401, 403, 404, 429, 500}),
    # The mail server, an admin's, and a test mail.
    ("get", "/admin/mail"): ("admin_mail_get", {200, 400, 401, 403, 429, 500}),
    ("put", "/admin/mail"): ("admin_mail_put", {200, 201, 400, 401, 403, 404, 412, 413, 428, 429, 500}),
    ("delete", "/admin/mail"): ("admin_mail_delete", {204, 400, 401, 403, 404, 412, 428, 429, 500}),
    ("post", "/admin/mail/test"): ("admin_mail_test", {200, 400, 401, 403, 429, 500}),
    # The provider that transcribes, an admin's; and a clip transcribed, a person's or
    # a service principal's.
    ("get", "/admin/speech"): ("admin_speech_get", {200, 400, 401, 403, 429, 500}),
    ("put", "/admin/speech"): ("admin_speech_put", {200, 400, 401, 403, 412, 413, 428, 429, 500}),
    ("post", "/speech/transcriptions"): ("speech_transcribe", {200, 400, 401, 403, 413, 429, 500}),
    ("get", "/admin/nodes"): ("admin_node_list", {200, 400, 401, 403, 429, 500}),
    ("get", "/admin/operations"): ("admin_operations_get", {200, 400, 401, 403, 429, 500}),
    # A node drained, and back to serving.
    ("post", "/admin/nodes/{name}/drain"): ("admin_node_drain", {200, 400, 401, 403, 404, 409, 413, 429, 500}),
    ("post", "/admin/nodes/{name}/undrain"): ("admin_node_undrain", {200, 400, 401, 403, 404, 429, 500}),
    # The folders of targets, a person's to browse and an admin's to manage.
    ("get", "/target-groups"): ("target_group_list", {200, 400, 401, 403, 429, 500}),
    ("get", "/admin/target-groups"): ("admin_target_group_list", {200, 400, 401, 403, 429, 500}),
    ("get", "/admin/target-groups/{path}"): ("admin_target_group_get", {200, 400, 401, 403, 404, 429, 500}),
    ("put", "/admin/target-groups/{path}"): ("admin_target_group_put", {200, 201, 400, 401, 403, 404, 412, 413, 428, 429, 500}),
    ("delete", "/admin/target-groups/{path}"): ("admin_target_group_delete", {204, 400, 401, 403, 404, 409, 412, 428, 429, 500}),
    ("post", "/admin/target-groups/{path}/move"): ("admin_target_group_move", {200, 400, 401, 403, 404, 412, 413, 429, 500}),
    ("post", "/admin/targets/{name}/group"): ("admin_target_group_set", {200, 400, 401, 403, 404, 413, 429, 500}),
    # A target given a new name.
    ("post", "/admin/targets/{name}/rename"): ("admin_target_rename", {200, 400, 401, 403, 404, 412, 413, 429, 500}),
    # Enrolment keys, and the computers that wait for an admin.
    ("get", "/admin/client-keys"): ("admin_client_key_list", {200, 400, 401, 403, 429, 500}),
    ("post", "/admin/client-keys"): ("admin_client_key_make", {201, 400, 401, 403, 413, 429, 500}),
    ("post", "/admin/client-keys/{id}/revoke"): ("admin_client_key_revoke", {200, 400, 401, 403, 404, 429, 500}),
    ("get", "/admin/waiting-computers"): ("admin_client_waiting_list", {200, 400, 401, 403, 429, 500}),
    ("get", "/admin/client-updates"): ("admin_client_updates_get", {200, 400, 401, 403, 429, 500}),
    ("post", "/admin/targets/{name}/client/admit"): ("admin_client_admit", {200, 400, 401, 403, 404, 429, 500}),
    # Test connection.
    ("post", "/admin/targets/{name}/test"): ("admin_target_test", {200, 400, 401, 403, 404, 429, 500}),
    # Salsa's SSH user CA.
    ("get", "/admin/ssh-user-ca"): ("admin_ssh_user_ca_get", {200, 400, 401, 403, 429, 500}),
    # A target's field templates.
    ("get", "/admin/targets/{name}/templates"): ("admin_field_template_list", {200, 400, 401, 403, 404, 429, 500}),
    ("put", "/admin/targets/{name}/templates/{template}"): ("admin_field_template_put", {200, 201, 400, 401, 403, 404, 412, 413, 428, 429, 500}),
    ("delete", "/admin/targets/{name}/templates/{template}"): ("admin_field_template_delete", {204, 400, 401, 403, 404, 412, 428, 429, 500}),
    ("post", "/admin/targets/{name}/client/refuse"): ("admin_client_refuse", {204, 400, 401, 403, 404, 429, 500}),
    ("get", "/providers"): ("provider_list", {200, 400, 401, 403, 429, 500}),
    ("get", "/runs"): ("run_list", {200, 400, 401, 403, 429, 500}),
    ("post", "/runs"): ("run_create", {200, 201, 400, 401, 403, 409, 413, 429, 500}),
    ("get", "/runs/{id}/events"): ("run_events", {200, 400, 401, 403, 404, 429, 500}),
    # A command to a run going on another node that didn't answer is 503 busy.
    ("post", "/runs/{id}/stop"): ("run_stop", {200, 400, 401, 403, 404, 429, 500, 503}),
    ("get", "/runs/{id}/confirmations/{approval}"): ("run_confirmation", {200, 400, 401, 403, 404, 429, 500, 503}),
    ("post", "/runs/{id}/confirmations/{approval}"): ("run_decide", {200, 400, 401, 403, 404, 412, 413, 429, 500, 503}),
    # A person's message to their run.
    ("post", "/runs/{id}/messages"): ("run_message", {200, 400, 401, 403, 404, 412, 413, 429, 500, 503}),
    # A person's wake of their run's wait.
    ("post", "/runs/{id}/ask-again"): ("run_ask_again", {200, 400, 401, 403, 404, 412, 429, 500, 503}),
    ("post", "/runs/{id}/wake"): ("run_wake", {200, 400, 401, 403, 404, 412, 429, 500, 503}),
    ("post", "/runs/{id}/done"): ("run_done", {200, 400, 401, 403, 404, 412, 429, 500, 503}),
    # The lease of a person's agents' sessions, or an embedder's backend's runs',
    # by DPoP (so 429).
    ("post", "/me/agent-sessions/{handle}/lease"): ("agent_session_lease", {200, 400, 401, 403, 404, 409, 413, 429, 500}),
    # A person's agents' confirmations and live sessions (a browser's sign-in alone, so no 429).
    ("get", "/me/approvals"): ("approval_list", {200, 400, 401, 403, 500}),
    ("get", "/me/approvals/{id}"): ("approval_get", {200, 400, 401, 403, 404, 500}),
    ("post", "/me/approvals/{id}"): ("approval_decide", {200, 400, 401, 403, 404, 412, 413, 500}),
    ("get", "/me/approvals/{id}/screen"): ("approval_screen", {200, 400, 401, 403, 404, 500}),
    ("get", "/me/agent-sessions"): ("agent_session_list", {200, 400, 401, 403, 500}),
    # What waits, in one read that may wait.
    ("get", "/me/waiting"): ("waiting_get", {200, 400, 401, 403, 500}),
    # A person's skills, which runs start from.
    ("get", "/skills"): ("skill_list", {200, 400, 401, 403, 429, 500}),
    ("get", "/skills/{name}"): ("skill_get", {200, 400, 401, 403, 404, 429, 500}),
    ("get", "/skills/{name}/versions"): ("skill_versions", {200, 400, 401, 403, 404, 429, 500}),
    ("put", "/skills/{name}"): ("skill_put", {200, 201, 400, 401, 403, 404, 412, 413, 428, 429, 500}),
    ("delete", "/skills/{name}"): ("skill_delete", {204, 400, 401, 403, 404, 412, 428, 429, 500}),
    # A skill's draft from a demonstration.
    ("post", "/skill-drafts"): ("skill_draft", {200, 400, 401, 403, 413, 429, 500}),
    # A person's browsers that notifications reach (a browser's sign-in alone, so no 429).
    ("get", "/me/push-subscriptions"): ("push_subscription_list", {200, 400, 401, 403, 500}),
    ("post", "/me/push-subscriptions"): ("push_subscription_create", {200, 201, 400, 401, 403, 413, 500}),
    ("delete", "/me/push-subscriptions/{id}"): ("push_subscription_delete", {204, 400, 401, 403, 404, 412, 428, 500}),
    # A person's link in each chat.
    ("get", "/me/chats/{chat}"): ("chat_link_get", {200, 400, 401, 403, 404, 500}),
    ("delete", "/me/chats/{chat}"): ("chat_link_delete", {204, 400, 401, 403, 404, 412, 428, 500}),
    ("post", "/me/chats/{chat}/code"): ("chat_link_code", {201, 400, 401, 403, 404, 500}),
}
# operationId -> (request schema, request body required, {status: response schema}).
# The operations on a person's session's files, folders and transfers.
TRANSFERS = [key for key, (op, _) in OPERATIONS.items()
             if op.startswith(("session_files", "session_folder", "session_transfer", "session_link"))]
BODIES = {
    "session_open": ("SessionOpenRequest", True, {200: "SessionOpened", 201: "SessionOpened"}),
    "session_list": (None, False, {200: "SessionList"}),
    "session_close": (None, False, {}),
    "shell_run": ("ShellRunRequest", True, {201: "JobResult"}),
    "shell_write": ("ShellWriteRequest", False, {200: "JobResult"}),
    "get_openapi": (None, False, {}),
    "fs_read": ("FsReadRequest", True, {200: "FileContent"}),
    "fs_write": ("FsWriteRequest", True, {200: "FileWritten"}),
    "observe": ("ObserveRequest", False, {200: "Observation"}),
    "act": ("ActRequest", True, {200: "ActResult"}),
    "wait_event": ("WaitEventRequest", False, {200: "LeaseEvent"}),
    "request_human": ("RequestHumanRequest", True, {200: "HumanRequested"}),
    "annotate": ("AnnotateRequest", True, {200: "Annotated"}),
    "target_register": ("TargetRegisterRequest", True, {200: "TargetRegistered", 201: "TargetRegistered"}),
    "target_remove": (None, False, {}),
    "embed_ticket": ("EmbedTicketRequest", True, {200: "EmbedTicket"}),
    "embed_events": (None, False, {200: "EmbedEvents"}),
    "embed_playback": ("EmbedPlaybackRequest", True, {200: "EmbedPlayback"}),
    "embed_files": ("EmbedFilesRequest", True, {200: "EmbedFiles"}),
    "me": (None, False, {200: "Me"}),
    "target_list": (None, False, {200: "TargetList"}),
    "target_get": (None, False, {200: "TargetDetail"}),
    "launch_create": ("LaunchRequest", True, {200: "Launch"}),
    "ticket_redeem": ("TicketRedeemRequest", True, {200: "Ticket"}),
    "admin_target_list": (None, False, {200: "AdminTargetList"}),
    "admin_target_get": (None, False, {200: "AdminTarget"}),
    "admin_target_put": ("TargetSettings", True, {200: "AdminTarget", 201: "AdminTarget"}),
    "admin_target_delete": (None, False, {}),
    "admin_target_client_code": (None, False, {201: "ClientCode"}),
    "admin_secret_list": (None, False, {200: "SecretList"}),
    "admin_secret_put": ("SecretWrite", True, {200: "Secret", 201: "Secret"}),
    "admin_secret_delete": (None, False, {}),
    "preferences_get": (None, False, {200: "UserPreferences"}),
    "preferences_put": ("Preferences", True, {200: "UserPreferences"}),
    "recent_target_list": (None, False, {200: "RecentTargetList"}),
    "passkey_list": (None, False, {200: "PasskeyList"}),
    "passkey_registration_start": (None, False, {200: "PasskeyRegistrationStart"}),
    "passkey_create": ("PasskeyRegistration", True, {201: "Passkey"}),
    "passkey_delete": (None, False, {}),
    "admin_user_list": (None, False, {200: "AdminUserList"}),
    "admin_user_get": (None, False, {200: "AdminUser"}),
    "admin_user_put": ("UserSettings", True, {200: "AdminUser"}),
    "admin_user_delete": (None, False, {200: "UserRemoved"}),
    "admin_role_list": (None, False, {200: "RoleList"}),
    "recording_list": (None, False, {200: "RecordingList"}),
    "recording_get": (None, False, {200: "Recording"}),
    "recording_cast": (None, False, {}),
    "recording_records": (None, False, {}),
    "recording_lines": (None, False, {200: "RecordingLines"}),
    "recording_video": (None, False, {}),
    "recording_checkpoint": (None, False, {}),
    "recording_trajectory": (None, False, {}),
    "recording_image": (None, False, {}),
    "live_session_list": (None, False, {200: "LiveSessionList"}),
    "live_session_thumbnail": (None, False, {}),
    # An upload's body is the file's bytes.
    "session_file_download": (None, False, {}),
    "session_file_upload": (None, False, {200: "FileUploaded"}),
    "session_files": (None, False, {200: "SessionFiles"}),
    "session_files_dismiss": (None, False, {}),
    "session_folder": (None, False, {200: "Folder"}),
    "session_folder_create": ("FolderCreate", True, {200: "FolderMade"}),
    "session_transfers": (None, False, {200: "TransferList"}),
    "session_transfer_create": ("TransferCreate", True, {201: "Transfer"}),
    "session_transfer": (None, False, {200: "Transfer"}),
    "session_transfer_cancel": (None, False, {}),
    "session_transfer_part": (None, False, {200: "PartTaken"}),
    "session_transfer_data": (None, False, {}),
    "session_link_create": (None, False, {201: "FileLinkMade"}),
    "session_link_close": (None, False, {}),
    "live_session_share": (None, False, {}),
    "live_session_ask_get": (None, False, {200: "AskState"}),
    "live_session_ask": ("AskRequest", True, {201: "Run"}),
    "admin_live_session_end": (None, False, {}),
    "audit_list": (None, False, {200: "AuditEntryList"}),
    "audit_export": (None, False, {}),
    "admin_principal_list": (None, False, {200: "AdminPrincipalList"}),
    "admin_principal_get": (None, False, {200: "AdminPrincipal"}),
    "admin_principal_needs": (None, False, {200: "AdminPrincipalNeeds"}),
    "admin_principal_put": ("PrincipalSettings", True, {200: "AdminPrincipal", 201: "AdminPrincipal"}),
    "admin_principal_delete": (None, False, {}),
    "admin_policy_get": (None, False, {200: "AdminPolicy"}),
    "admin_policy_put": ("PolicyWrite", True, {200: "AdminPolicy"}),
    "admin_policy_check": ("PolicyWrite", True, {200: "PolicyCheck"}),
    "admin_host_fetch": ("HostFetchRequest", True, {200: "HostIdentity"}),
    "admin_invitation_list": (None, False, {200: "InvitationList"}),
    "admin_invitation_create": ("NewInvitation", True, {201: "InvitationCreated"}),
    "admin_invitation_withdraw": (None, False, {}),
    "admin_email_grant": ("EmailGrant", True, {200: "EmailGrant"}),
    "admin_kill_list": (None, False, {200: "AdminKillList"}),
    "admin_agent_kill": ("KillRequest", False, {200: "AdminKill"}),
    "admin_agent_lift": (None, False, {}),
    "admin_client_list": (None, False, {200: "AdminClientList"}),
    "admin_client_put": ("ClientSettings", True, {200: "AdminClient", 201: "AdminClient"}),
    "admin_client_delete": (None, False, {}),
    "admin_connector_token_list": (None, False, {200: "AdminConnectorTokenList"}),
    "admin_connector_token_revoke": (None, False, {}),
    "admin_settings_get": (None, False, {200: "AdminSettings"}),
    "app_list": (None, False, {200: "ConnectedAppList"}),
    "app_revoke": (None, False, {}),
    "connector_token_list": (None, False, {200: "ConnectorTokenList"}),
    "connector_token_create": ("ConnectorTokenRequest", True, {201: "ConnectorTokenCreated"}),
    "connector_token_revoke": (None, False, {}),
    "agent_kill": ("KillRequest", False, {200: "AdminKill"}),
    "agent_lift": (None, False, {}),
    "authorization_request_get": (None, False, {200: "AuthorizationRequest"}),
    "authorization_request_decide": ("AuthorizationDecision", True, {200: "AuthorizationDecided"}),
    # Agents in the app.
    "admin_provider_list": (None, False, {200: "AdminProviderList"}),
    "admin_provider_put": ("ProviderWrite", True, {200: "AdminProvider", 201: "AdminProvider"}),
    "admin_provider_delete": (None, False, {}),
    "admin_provider_test": (None, False, {200: "ProviderTest"}),
    "admin_mail_get": (None, False, {200: "AdminMail"}),
    "admin_mail_put": ("MailWrite", True, {200: "AdminMail", 201: "AdminMail"}),
    "admin_mail_delete": (None, False, {}),
    "admin_mail_test": (None, False, {200: "MailTest"}),
    "admin_speech_get": (None, False, {200: "AdminSpeech"}),
    "admin_speech_put": ("SpeechSettings", True, {200: "AdminSpeech"}),
    "speech_transcribe": (None, False, {200: "SpeechTranscript"}),
    "admin_node_list": (None, False, {200: "AdminNodeList"}),
    "admin_operations_get": (None, False, {200: "AdminOperations"}),
    "admin_node_drain": ("NodeDrain", True, {200: "AdminNode"}),
    "admin_node_undrain": (None, False, {200: "AdminNode"}),
    "target_group_list": (None, False, {200: "TargetGroupList"}),
    "admin_target_group_list": (None, False, {200: "AdminTargetGroupList"}),
    "admin_target_group_get": (None, False, {200: "AdminTargetGroup"}),
    "admin_target_group_put": ("TargetGroupSettings", True, {200: "AdminTargetGroup", 201: "AdminTargetGroup"}),
    "admin_target_group_delete": (None, False, {}),
    "admin_target_group_move": ("TargetGroupMove", True, {200: "AdminTargetGroup"}),
    "admin_target_group_set": ("TargetGroupChoice", True, {200: "AdminTarget"}),
    "admin_target_rename": ("TargetRename", True, {200: "AdminTarget"}),
    "admin_client_key_list": (None, False, {200: "AdminClientKeyList"}),
    "admin_client_key_make": ("ClientKeyInput", True, {201: "ClientKeyMade"}),
    "admin_client_key_revoke": (None, False, {200: "AdminClientKey"}),
    "admin_client_waiting_list": (None, False, {200: "WaitingComputerList"}),
    "admin_client_updates_get": (None, False, {200: "ClientUpdates"}),
    "admin_client_admit": (None, False, {200: "AdminTarget"}),
    "admin_target_test": (None, False, {200: "TargetTest"}),
    "admin_ssh_user_ca_get": (None, False, {200: "SshUserCa"}),
    "admin_field_template_list": (None, False, {200: "FieldTemplateList"}),
    "admin_field_template_put": ("FieldTemplateWrite", True, {200: "FieldTemplate", 201: "FieldTemplate"}),
    "admin_field_template_delete": (None, False, {}),
    "admin_client_refuse": (None, False, {}),
    "provider_list": (None, False, {200: "ProviderList"}),
    "run_list": (None, False, {200: "RunList"}),
    "run_create": ("RunRequest", True, {200: "Run", 201: "Run"}),
    "run_events": (None, False, {200: "RunEvents"}),
    "run_stop": (None, False, {200: "Run"}),
    "run_confirmation": (None, False, {200: "RunConfirmation"}),
    "run_decide": ("RunDecision", True, {200: "RunDecided"}),
    "run_message": ("RunMessage", True, {200: "RunEvent"}),
    "run_ask_again": (None, False, {200: "Run"}),
    "run_wake": (None, False, {200: "Run"}),
    "run_done": (None, False, {200: "Run"}),
    "agent_session_lease": ("LeaseChange", True, {200: "AgentSessionLease"}),
    "approval_list": (None, False, {200: "ApprovalList"}),
    "approval_get": (None, False, {200: "Approval"}),
    "approval_decide": ("ApprovalDecision", True, {200: "Approval"}),
    "approval_screen": (None, False, {}),
    "agent_session_list": (None, False, {200: "AgentSessionList"}),
    "waiting_get": (None, False, {200: "Waiting"}),
    "skill_list": (None, False, {200: "SkillList"}),
    "skill_get": (None, False, {200: "Skill"}),
    "skill_versions": (None, False, {200: "SkillVersionList"}),
    "skill_put": ("SkillWrite", True, {200: "Skill", 201: "Skill"}),
    "skill_delete": (None, False, {}),
    "skill_draft": ("SkillDraftRequest", True, {200: "SkillDraft"}),
    "push_subscription_list": (None, False, {200: "PushSubscriptionList"}),
    "push_subscription_create": ("PushSubscriptionCreate", True, {200: "PushSubscription", 201: "PushSubscription"}),
    "push_subscription_delete": (None, False, {}),
    "chat_link_get": (None, False, {200: "ChatLink"}),
    "chat_link_delete": (None, False, {}),
    "chat_link_code": (None, False, {201: "ChatLinkCode"}),
}
# The binary answers, by operation and status: the media type, whose schema is exactly {"type":
# "string", "format": "binary"} (a description beside it), and whose body isn't JSON.
MEDIA = {("recording_cast", 200): "application/x-asciicast",
         ("recording_records", 200): "application/vnd.salsa.records",
         # Item 73: a desktop recording's video, whole or a range of it.
         ("recording_video", 200): "video/mp4",
         ("recording_video", 206): "video/mp4",
         # A checkpoint's records.
         ("recording_checkpoint", 200): "application/vnd.salsa.records",
         # A trajectory's lines, and an image of it.
         ("recording_trajectory", 200): "application/jsonl",
         ("recording_image", 200): "image/png, image/jpeg",
         # The audit log's export.
         ("audit_export", 200): "application/jsonl",
         # A desktop's JPEG or a terminal's text (the types joined by ", ").
         ("live_session_thumbnail", 200): "image/jpeg, text/plain",
         # The screen a desktop act was held on; a JPEG when the observation's PNG was over
         # max_bytes.
         ("approval_screen", 200): "image/png, image/jpeg",
         # A downloaded file.
         ("session_file_download", 200): "application/octet-stream",
         # A transfer's file, whole or a range of it, or several as an archive.
         ("session_transfer_data", 200): "application/octet-stream, application/zip",
         ("session_transfer_data", 206): "application/octet-stream"}
# The operations whose request body is bytes, by their media type (BODIES has no schema for
# them).
BINARY_REQUESTS = {"session_file_upload": "application/octet-stream",
                   "session_transfer_part": "application/octet-stream",
                   # A clip, as a browser records it.
                   "speech_transcribe": "audio/webm, audio/mp4, audio/ogg"}
REQUEST_SCHEMAS = {"SessionOpenRequest", "ShellRunRequest", "ShellWriteRequest", "FsReadRequest", "FsWriteRequest",
                   "TargetRegisterRequest", "EmbedTicketRequest", "EmbedPlaybackRequest", "EmbedFilesRequest", "LaunchRequest", "TicketRedeemRequest",
                   "ObserveRequest", "ActRequest", "TargetSettings", "SecretWrite", "Preferences",
                   "PasskeyRegistration", "UserSettings",
                   "PrincipalSettings", "PolicyWrite", "KillRequest",
                   "ConnectorTokenRequest",
                   "ClientSettings",
                   # Agents in the app.
                   "ProviderWrite", "RunRequest", "RunDecision",
                   "RunMessage",
                   "LeaseChange",
                   "ApprovalDecision",
                   "HostFetchRequest",
                   "SkillWrite",
                   "SkillDraftRequest", "DemonstrationStep",
                   "PushSubscriptionCreate", "PushSubscriptionKeys",
                   "MailWrite",
                   "SpeechSettings",
                   "TargetGroupSettings", "TargetGroupMove", "TargetGroupChoice",
                   "ClientKeyInput",
                   "AnnotateRequest"}
RESPONSE_SCHEMAS = {"Error", "Session", "SessionOpened", "SessionList", "JobResult", "Screen", "FileContent", "FileWritten",
                    "TargetRegistered", "EmbedTicket", "EmbedPlayback", "EmbedFiles", "Problem", "Me", "Target", "TargetDetail", "TargetList", "Launch",
                    "Ticket", "Observation", "ActResult", "AdminTarget", "AdminTargetList", "Secret", "SecretList",
                    "UserPreferences", "Passkey", "PasskeyList", "PasskeyRegistrationStart", "AdminUser",
                    "AdminUserList", "RoleList", "Recording", "RecordingList", "RecordingVerification",
                    "RecordingLines", "Participant", "LiveSession", "LiveSessionList", "AuditEntry",
                    "AuditEntryList",
                    "AdminPrincipal", "AdminPrincipalList", "AdminPolicy", "PolicyCheck", "AdminKill",
                    "AdminKillList",
                    "ConnectedApp", "ConnectedAppList", "ConnectorToken", "ConnectorTokenList",
                    "ConnectorTokenCreated", "AgentKillState",
                    "AdminClient", "AdminClientGrant", "AdminClientList", "AdminConnectorToken",
                    "AdminConnectorTokenList", "AdminSettings", "SettingsSection", "SettingsKey",
                    "SshUserCa",
                    # Agents in the app.
                    "ProviderSettings", "AdminProvider", "AdminProviderList", "ProviderTest", "ProviderList", "Run",
                    "RunList", "RunEvent", "RunEvents", "RunDecided",
                    "RunLapse", "RunWait",
                    "RunStep",
                    "Approval", "ApprovalList", "ApprovalScreen", "ApprovalSafetyCheck", "AgentSession",
                    "AgentSessionList",
                    "Waiting",
                    "HostIdentity", "HostSshKey", "HostRdpCertificate",
                    # Test connection.
                    "TargetTest",
                    "RecentTarget", "RecentTargetList",
                    "Skill", "SkillList", "RunSkill",
                    "SkillDraft",
                    "PushSubscription", "PushSubscriptionList",
                    "TeamsLinkCode",
                    "ClientStatus", "ClientCode",
                    "EmbedEvents", "EmbedEvent",
                    "FileUploaded",
                    "AdminMail", "AppMailServer", "MailSettings", "MailTest",
                    "AdminSpeech", "SpeechTranscript",
                    "AdminNode", "AdminNodeList",
                    "AdminOperations", "WaitingApprover", "ServedCertificate", "OutageState",
                    "TargetGroup", "TargetGroupList", "AdminTargetGroup", "AdminTargetGroupList",
                    "AdminClientKey", "AdminClientKeyList", "ClientKeyMade", "WaitingComputer",
                    "WaitingComputerList",
                    "Annotated"}
# Error code -> the HTTP statuses it goes with.
CODES = {
    "unauthenticated": {401},
    "forbidden": {403},
    "permission_denied": {403},
    "target_denied": {403},
    "policy_denied": {403},
    "agent_killed": {403},
    "control_revoked": {403},
    "paused": {403},
    "observer_required": {403},
    "invalid_request": {400, 413},
    "not_found": {404},
    "session_expired": {410},
    "precondition_failed": {409},
    "out_of_bounds": {400},
    "target_unavailable": {503},
    "recording_behind": {503},
    "host_key_mismatch": {502},
    "auth_failed": {502},
    "internal": {500},
    # The store is away (its Postgres stopped or unreachable), in both forms.
    "store_away": {503},
    "rate_limited": {429},
    # Too many launches in progress; a session's or a run's node that didn't answer the node the
    # call reached, in both forms.
    "busy": {503},
    # An edit without its precondition, with an old tag, and a create whose name is
    # taken; problem details codes only.
    "precondition_required": {428},
    "stale": {412},
    "exists": {412},
    # A recording that fails verification, and skipped lines that can't be read; problem details
    # codes only (the old page's routes answer them in the envelope, outside the document).
    "recording_invalid": {409},
    "history_unavailable": {409},
    # An admin's risky change needs a recent passkey; problem details only.
    "step_up_required": {403},
}
# The codes only problem details carry: the envelope's enum is CODES without them.
PROBLEM_ONLY = {"precondition_required", "stale", "exists", "recording_invalid", "history_unavailable",
                "step_up_required"}
# The codes whose `retryable` is true.
RETRYABLE = {"target_unavailable", "recording_behind", "rate_limited", "control_revoked", "paused",
             "observer_required", "busy", "store_away"}
# The operations under the product conventions. Their error responses are
# `application/problem+json` with the Problem schema, and each names its security: `session` is a
# browser's sign-in cookie (in --dev, a same-origin request with no credentials is the dev user),
# and the redeem takes none (its code is the credential).
PROBLEM = {"me", "target_list", "target_get", "launch_create", "ticket_redeem",
           # The admin operations.
           "admin_target_list", "admin_target_get", "admin_target_put", "admin_target_delete",
           "admin_secret_list", "admin_secret_put", "admin_secret_delete",
           # A person's preferences.
           "preferences_get", "preferences_put",
           # A person's passkeys, and users and roles.
           "passkey_list", "passkey_registration_start", "passkey_create", "passkey_delete",
           "admin_user_list", "admin_user_get", "admin_user_put", "admin_user_delete", "admin_role_list",
           # The recordings.
           "recording_list", "recording_get", "recording_cast", "recording_records", "recording_lines",
           # Item 73.
           "recording_video",
           "recording_checkpoint",
           "recording_trajectory", "recording_image",
           # The live sessions and the audit log.
           "live_session_list", "admin_live_session_end", "audit_list", "audit_export",
           "live_session_thumbnail",
           "session_file_download", "session_file_upload",
           "session_files", "session_files_dismiss", "session_folder", "session_folder_create", "session_transfers",
           "session_transfer_create", "session_transfer", "session_transfer_cancel", "session_transfer_part",
           "session_transfer_data",
           "session_link_create", "session_link_close",
           "live_session_share",
           "live_session_ask_get", "live_session_ask",
           # Agents' access, an admin's.
           "admin_principal_list", "admin_principal_get", "admin_principal_needs", "admin_principal_put",
           "admin_principal_delete",
           "admin_policy_get", "admin_policy_put", "admin_policy_check", "admin_kill_list", "admin_agent_kill",
           "admin_agent_lift",
           # A person's own agents' access.
           "app_list", "app_revoke", "connector_token_list", "connector_token_create",
           "connector_token_revoke", "agent_kill", "agent_lift",
           # Agents' access for admins.
           "admin_client_list", "admin_client_put", "admin_client_delete", "admin_connector_token_list",
           "admin_connector_token_revoke", "admin_settings_get",
           # The consent page's two.
           "authorization_request_get", "authorization_request_decide",
           # Agents in the app: LLM providers and a person's runs.
           "admin_provider_list", "admin_provider_put", "admin_provider_delete", "admin_provider_test", "provider_list",
           "run_list", "run_create", "run_events", "run_stop", "run_confirmation", "run_decide",
           # A person's message to their run.
           "run_message",
           # A person's wake of their run's wait.
           "run_wake",
           # A person asks again for what nobody confirmed in time.
           "run_ask_again",
           # A person ends a run that answered in words, done.
           "run_done",
           # The lease of a person's agents' sessions.
           "agent_session_lease",
           # A person's agents' confirmations and live sessions.
           "approval_list", "approval_get", "approval_decide", "approval_screen", "agent_session_list",
           # What waits, in one read.
           "waiting_get",
           # A host's key or certificate, fetched for a pin.
           "admin_host_fetch",
           # Invitations, and roles granted to an email.
           "admin_invitation_list", "admin_invitation_create", "admin_invitation_withdraw",
           "admin_email_grant",
           # Home's recent targets.
           "recent_target_list",
           # A person's skills.
           "skill_list", "skill_get", "skill_versions", "skill_put", "skill_delete",
           # A skill's draft.
           "skill_draft",
           # A person's browsers that notifications reach.
           "push_subscription_list", "push_subscription_create", "push_subscription_delete",
           # A person's links in chats.
           "chat_link_get", "chat_link_code", "chat_link_delete",
           # A client target's enrolment code.
           "admin_target_client_code",
           # The mail server, and a test mail.
           "admin_mail_get", "admin_mail_put", "admin_mail_delete", "admin_mail_test",
           # Speech to text.
           "admin_speech_get", "admin_speech_put", "speech_transcribe",
           # The instance's nodes.
           "admin_node_list",
           # What needs an admin.
           "admin_operations_get",
           # A node drained, and back to serving.
           "admin_node_drain", "admin_node_undrain",
           # The folders of targets.
           "target_group_list", "admin_target_group_list", "admin_target_group_get",
           "admin_target_group_put", "admin_target_group_delete", "admin_target_group_move",
           "admin_target_group_set",
           # A target given a new name.
           "admin_target_rename",
           # Enrolment keys, and the computers that wait.
           "admin_client_key_list", "admin_client_key_make", "admin_client_key_revoke", "admin_client_waiting_list", "admin_client_admit", "admin_client_refuse",
           # The clients' updates.
           "admin_client_updates_get",
           # Test connection.
           "admin_target_test",
           # Salsa's SSH user CA.
           "admin_ssh_user_ca_get",
           # A target's field templates.
           "admin_field_template_list", "admin_field_template_put", "admin_field_template_delete"}
SECURITY = {
    "me": [{"dpop": []}, {"session": []}],
    "target_list": [{"dpop": []}, {"session": []}],
    "target_get": [{"dpop": []}, {"session": []}],
    # Or a sign-in by Guacamole's encrypted JSON, in the iframe page at Guacamole's address,
    # `Authorization: Guacamole <session>`.
    "launch_create": [{"session": []}, {"guacamole": []}],
    "ticket_redeem": [],
    # An admin's operations take a DPoP token (an embedder's backend) or a browser's session.
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "admin_target_list", "admin_target_get", "admin_target_put", "admin_target_delete",
        "admin_secret_list", "admin_secret_put", "admin_secret_delete")},
    # Preferences, a DPoP principal's own or a browser's user's, as me's.
    "preferences_get": [{"dpop": []}, {"session": []}],
    "preferences_put": [{"dpop": []}, {"session": []}],
    # A person's home, by a browser's sign-in alone.
    "recent_target_list": [{"session": []}],
    # A person's passkeys take a browser's sign-in alone (WebAuthn needs a person at a
    # browser); users and roles are an admin's, by DPoP or a browser's session, as the admin operations are.
    **{op: [{"session": []}] for op in (
        "passkey_list", "passkey_registration_start", "passkey_create", "passkey_delete")},
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "admin_user_list", "admin_user_get", "admin_user_put", "admin_user_delete", "admin_role_list")},
    # The recordings, by DPoP (a principal's own) or a browser's session; a recording's records
    # and cast by a playback grant too, an embedder's page's.
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "recording_list", "recording_get", "recording_lines", "recording_video",
        "recording_trajectory", "recording_image")},
    **{op: [{"dpop": []}, {"session": []}, {"playback": []}]
       for op in ("recording_cast", "recording_records", "recording_checkpoint")},
    # The live sessions and the audit log, by DPoP (an admin's backend) or a browser's session.
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "live_session_list", "admin_live_session_end", "audit_list", "audit_export")},
    # As the list.
    "live_session_thumbnail": [{"dpop": []}, {"session": []}],
    # A person's own terminal session's files, by a browser's sign-in alone.
    # An embed terminal's files by a file grant too, an embedder's page's.
    "session_file_download": [{"session": []}, {"files": []}],
    "session_file_upload": [{"session": []}, {"files": []}],
    # Its files, folders and transfers, alike; a download also by the key in its own address.
    "session_files": [{"session": []}, {"files": []}],
    "session_files_dismiss": [{"session": []}, {"files": []}],
    "session_folder": [{"session": []}, {"files": []}],
    "session_folder_create": [{"session": []}, {"files": []}],
    "session_transfers": [{"session": []}, {"files": []}],
    "session_transfer_create": [{"session": []}, {"files": []}],
    "session_transfer": [{"session": []}, {"files": []}],
    "session_transfer_cancel": [{"session": []}, {"files": []}],
    "session_transfer_part": [{"session": []}, {"files": []}],
    "session_transfer_data": [{"session": []}, {"files": []}, {"transfer_key": []}],
    "session_link_create": [{"session": []}],
    "session_link_close": [{"session": []}],
    # A person's own session, by a browser's sign-in alone.
    "live_session_share": [{"session": []}],
    # A person's own desktop, by a browser's sign-in alone.
    "live_session_ask_get": [{"session": []}],
    "live_session_ask": [{"session": []}],
    # Agents' access, an admin's, by DPoP (an admin's backend) or a browser's session.
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "admin_principal_list", "admin_principal_get", "admin_principal_needs", "admin_principal_put",
        "admin_principal_delete",
        "admin_policy_get", "admin_policy_put", "admin_policy_check", "admin_kill_list", "admin_agent_kill",
        "admin_agent_lift")},
    # As those above.
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "admin_client_list", "admin_client_put", "admin_client_delete", "admin_connector_token_list",
        "admin_connector_token_revoke", "admin_settings_get")},
    # What acts for a person is the person's to manage, by a browser's sign-in alone.
    **{op: [{"session": []}] for op in (
        "app_list", "app_revoke", "connector_token_list", "connector_token_create",
        "connector_token_revoke", "agent_kill", "agent_lift")},
    # A person's consent, by a browser's sign-in alone.
    "authorization_request_get": [{"session": []}],
    "authorization_request_decide": [{"session": []}],
    # Agents in the app: providers are an admin's, by DPoP or a browser's session; runs are a person's, by a
    # browser's sign-in, or an embedder's backend's, by DPoP (the embed kit).
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "admin_provider_list", "admin_provider_put", "admin_provider_delete", "admin_provider_test")},
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "provider_list", "run_list", "run_create", "run_events", "run_stop", "run_confirmation", "run_decide",
        "run_message", "run_ask_again", "run_wake", "run_done")},
    # Who acts on a person's agents' sessions is the person's, by a browser's sign-in; on an
    # embedder's runs' sessions, its backend's, by DPoP.
    "agent_session_lease": [{"dpop": []}, {"session": []}],
    # A person's agents' confirmations and live sessions are theirs, by a browser's sign-in alone.
    **{op: [{"session": []}] for op in (
        "approval_list", "approval_get", "approval_decide", "approval_screen", "agent_session_list",
        "waiting_get")},
    # An admin's, by DPoP or a browser's session, as the admin operations are.
    "admin_host_fetch": [{"dpop": []}, {"session": []}],
    # An admin's, by DPoP or a browser's session, as the admin operations are.
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "admin_invitation_list", "admin_invitation_create", "admin_invitation_withdraw", "admin_email_grant")},
    # A person's, by a browser's sign-in, or a service principal's, by DPoP, as runs.
    **{op: [{"dpop": []}, {"session": []}] for op in ("skill_list", "skill_get", "skill_versions", "skill_put", "skill_delete", "skill_draft")},
    # A browser's push subscription is its own, by a browser's sign-in alone.
    **{op: [{"session": []}] for op in (
        "push_subscription_list", "push_subscription_create", "push_subscription_delete")},
    # A person links their own chat accounts, by a browser's sign-in alone.
    **{op: [{"session": []}] for op in ("chat_link_get", "chat_link_code", "chat_link_delete")},
    # An admin's, by DPoP or a browser's session, as the admin operations are.
    "admin_target_client_code": [{"dpop": []}, {"session": []}],
    # An admin's, by DPoP or a browser's session.
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "admin_mail_get", "admin_mail_put", "admin_mail_delete", "admin_mail_test")},
    # An admin's, and a person's or a service principal's, by DPoP or a browser's session.
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "admin_speech_get", "admin_speech_put", "speech_transcribe")},
    # An admin's, by DPoP or a browser's session.
    "admin_node_list": [{"dpop": []}, {"session": []}],
    "admin_operations_get": [{"dpop": []}, {"session": []}],
    # An admin's, as the list.
    **{op: [{"dpop": []}, {"session": []}] for op in ("admin_node_drain", "admin_node_undrain")},
    # A person's folders as target_list's targets, and an admin's as the admin operations are.
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "target_group_list", "admin_target_group_list", "admin_target_group_get", "admin_target_group_put",
        "admin_target_group_delete", "admin_target_group_move", "admin_target_group_set")},
    # An admin's, as the admin operations are.
    "admin_target_rename": [{"dpop": []}, {"session": []}],
    # An admin's, by DPoP or a browser's session, as the admin operations are.
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "admin_client_key_list", "admin_client_key_make", "admin_client_key_revoke", "admin_client_waiting_list", "admin_client_admit", "admin_client_refuse",
        "admin_client_updates_get")},
    # Test connection: an admin's, as the admin operations are.
    "admin_target_test": [{"dpop": []}, {"session": []}],
    # An admin's, as the admin operations are.
    "admin_ssh_user_ca_get": [{"dpop": []}, {"session": []}],
    # An admin's, as the admin operations are.
    **{op: [{"dpop": []}, {"session": []}] for op in (
        "admin_field_template_list", "admin_field_template_put", "admin_field_template_delete")},
}
# The operations a DPoP token can't call: the corpus and the flows send them no Authorization.
NO_TOKEN = {op for op, sec in SECURITY.items() if {"dpop": []} not in sec}
# Statuses the live check can't reach in its time: launch_create's 503 needs 10,000 launch codes
# outstanding (salsa-control's MAX_LAUNCHES), which salsa-control's own test fills. The
# passkey operations' answers to a person who signs in are login mode's, which this --dev server
# isn't (its browser gets their 403): gate 56's passkeys.sh reaches them, and its e2e tests make and
# remove passkeys; registration_start's 503 needs 10,000 ceremonies, as launch_create's does.
# recording_lines' 200 needs a live terminal session with a gap, which only a browser or a probe
# makes (these flows speak the agent API); gate 57's recordings.api reaches it.
# --dev's browser has no apps or tokens (403), so their lists' 200s, a token made and revoked, and
# an app revoked are login mode's, which checks/app/mine.sh and the app's e2e tests reach; as is
# agent_lift's 403 for an admin's kill (dev's kills are all its own).
# --dev has no authorization server and its browser is no person (403), so a request's read and
# decision (200, 404) are login mode's, which checks/app/consent.sh and app-consent.spec.ts reach;
# their 503 needs 10,000 codes outstanding, which salsa-control's own test fills.
# --dev's browser makes no connector tokens, so an admin's revoke of one (204, and 412 for an old tag) is
# login mode's, which checks/app/admin-views.sh reaches. Agents in the app: a run's confirmation needs a held
# act, which a target tagged prod holds and these targets aren't: checks/app/runs.sh confirm decides one (200)
# and decides it again (412).
# A message needs a run that goes on, which these flows' runs don't (theirs fails at once):
# checks/app/runs.sh chat sends one (200). So does a wake, which needs a sleeping run:
# checks/app/runs.sh wait wakes one (200). So does a run's end by its
# person, which needs a run that asks: checks/app/runs.sh chat ends one (200).
# A confirmation needs a call held over MCP (REST's are policy_denied), which these flows don't make:
# checks/app/confirms.sh reads one (200), its screen (200), decides it (200) and decides it again
# (412).
# --dev signs no one in, so it makes no invitation (403): checks/app/invites.sh makes one (201) in
# login mode, and app-invite.spec.ts uses one.
# A file grant (200) is for an embed terminal session, which needs a browser's SWP: files_api_tests'
# router test and embed-files.spec.ts make one.
# A share (204) is of a person's session, which needs a browser's SWP: the router test
# (a_shared_session_is_watched_by_who_may_use_its_target) and app-share.spec.ts make one.
# openapi.sh's [embed] names the dev principal, the only one --dev has, so the events stream's
# "not enabled" (404) is login mode's: checks/embed/events.sh reaches it.
# These flows' --dev server has no chat bot, so a link code (201) and a link to remove (204, 412)
# are a bot's: app-teams.spec.ts and app-chats.spec.ts make a code, link and unlink through the
# bots' stand-ins, and chat_api.rs's, teams/tests.rs's and chat/tests.rs's tests cover the tag.
UNEXERCISED = {("embed_events", 404), ("embed_files", 200), ("live_session_share", 204),
               ("chat_link_code", 201), ("chat_link_delete", 204), ("chat_link_delete", 412),
               ("run_confirmation", 200), ("run_decide", 200), ("run_decide", 412), ("run_message", 200), ("run_ask_again", 200), ("run_wake", 200), ("run_done", 200), ("admin_invitation_create", 201),
               ("approval_get", 200), ("approval_decide", 200), ("approval_decide", 412),
               ("approval_screen", 200),
               ("admin_connector_token_revoke", 204), ("admin_connector_token_revoke", 412),
               ("authorization_request_get", 200), ("authorization_request_get", 404),
               ("authorization_request_get", 503), ("authorization_request_decide", 200),
               ("authorization_request_decide", 404), ("authorization_request_decide", 503),
               ("app_list", 200), ("app_revoke", 204), ("app_revoke", 404), ("app_revoke", 412),
               ("connector_token_list", 200), ("connector_token_create", 201),
               ("connector_token_revoke", 204), ("connector_token_revoke", 404),
               ("connector_token_revoke", 412),
               ("launch_create", 503), ("passkey_list", 200), ("passkey_registration_start", 200),
               ("passkey_registration_start", 503), ("passkey_create", 201), ("passkey_delete", 204),
               ("passkey_delete", 404), ("passkey_delete", 412), ("recording_lines", 200),
               # A template is made from a confirmed type_secret, which these flows never hold
               # (as approval_get's 200).
               ("admin_field_template_put", 200), ("admin_field_template_put", 201),
               ("admin_field_template_put", 412), ("admin_field_template_delete", 204),
               ("admin_field_template_delete", 412),
               # What needs a person's own desktop session (the Rust tests' and
               # app-ask-about-this-screen.spec.ts's).
               ("live_session_ask_get", 200), ("live_session_ask", 201), ("live_session_ask", 412),
               ("live_session_ask", 413),
               # What needs a person's terminal session (files_flows).
               *((op, status) for op in ("session_file_download", "session_file_upload")
                 for status in (200, 409, 413, 503)),
               # And for its transfers (files_transfers_tests).
               *((OPERATIONS[key][0], status) for key in TRANSFERS for status in OPERATIONS[key][1]
                 if status not in (400, 401, 403, 404, 500))}
JOB_STATUSES = {"queued", "running", "exited", "lost"}
ENCODINGS = {"utf-8", "base64"}

problems = []


def bad(message):
    problems.append(message)
    print(f"FAIL: {message}", file=sys.stderr)


def short(value, n=120):
    text = value if isinstance(value, str) else json.dumps(value, ensure_ascii=False)
    return text if len(text) <= n else f"{text[:n]}… ({len(text)} chars)"


def escape(part):
    return str(part).replace("~", "~0").replace("/", "~1")


def pointer(*parts):
    return "".join("/" + escape(p) for p in parts)


def lookup(doc, ptr):
    node = doc
    for part in ptr.split("/")[1:]:
        part = part.replace("~1", "/").replace("~0", "~")
        node = node[int(part)] if isinstance(node, list) else node[part]
    return node


def resolve(doc, node, ptr):
    """Follows local `$ref`s from `node` (found at `ptr`): the node and its pointer."""
    seen = set()
    while isinstance(node, dict) and isinstance(node.get("$ref"), str) and node["$ref"].startswith("#/"):
        ptr = node["$ref"][1:]
        if ptr in seen:
            raise ValueError(f"a $ref cycle at {ptr}")
        seen.add(ptr)
        node = lookup(doc, ptr)
    return node, ptr


def match(template, path):
    want, got = template.split("/"), path.split("/")
    if len(want) != len(got):
        return False
    return all(w == g or (w.startswith("{") and w.endswith("}") and g) for w, g in zip(want, got, strict=True))


def find_op(method, path):
    path = path.split("?", 1)[0]
    for (m, template) in OPERATIONS:
        if m == method and match(template, path):
            return (m, template)
    return None


class Doc:
    def __init__(self, path):
        self.text = Path(path).read_text()
        self.data = json.loads(self.text)
        self.registry = Registry().with_resource(DOC_URI, DRAFT202012.create_resource(self.data))
        self.validators = {}

    def validator(self, ptr):
        if ptr not in self.validators:
            ref = DOC_URI + "#" + urllib.parse.quote(ptr, safe="/~")
            self.validators[ptr] = Draft202012Validator({"$ref": ref}, registry=self.registry)
        return self.validators[ptr]

    def op(self, key):
        method, template = key
        return self.data.get("paths", {}).get(template, {}).get(method)

    def response_schema_ptr(self, key, status):
        """The pointer of the JSON schema of `key`'s response `status`, or None."""
        method, template = key
        ptr = pointer("paths", template, method, "responses", str(status))
        try:
            resp, ptr = resolve(self.data, lookup(self.data, ptr), ptr)
        except (KeyError, IndexError, ValueError):
            return None
        for media in ("application/json", "application/problem+json"):
            if "schema" in resp.get("content", {}).get(media, {}):
                return ptr + pointer("content", media, "schema")
        return None

    def request_schema(self, key):
        """(pointer of the request body's JSON schema, required), or (None, False)."""
        method, template = key
        ptr = pointer("paths", template, method, "requestBody")
        try:
            body, ptr = resolve(self.data, lookup(self.data, ptr), ptr)
        except (KeyError, IndexError, ValueError):
            return None, False
        return ptr + pointer("content", "application/json", "schema"), bool(body.get("required"))


# ---------------------------------------------------------------------------------------------
# validate


def walk(doc, node, ptr, visit, seen):
    """Calls visit(schema, ptr) on `node` and on every schema that describes a value inside it
    (properties, items, map values and the alternatives of anyOf and oneOf), following local refs.
    Overlays such as if/then/else, not and allOf only constrain, so they aren't visited."""
    node, ptr = resolve(doc, node, ptr)
    if ptr in seen or not isinstance(node, dict):
        return
    seen.add(ptr)
    visit(node, ptr)
    for name, sub in node.get("properties", {}).items():
        walk(doc, sub, ptr + pointer("properties", name), visit, seen)
    for key in ("items", "additionalProperties"):
        if isinstance(node.get(key), dict):
            walk(doc, node[key], ptr + pointer(key), visit, seen)
    for key in ("anyOf", "oneOf", "prefixItems"):
        for i, sub in enumerate(node.get(key, [])):
            walk(doc, sub, ptr + pointer(key, i), visit, seen)


def enum_of(doc, schema_name, *path):
    """The `enum` of the property at `path` (through `properties`) in a component schema."""
    ptr = pointer("components", "schemas", schema_name)
    node, ptr = resolve(doc, lookup(doc, ptr), ptr)
    for name in path:
        node, ptr = resolve(doc, node.get("properties", {}).get(name, {}), ptr + pointer("properties", name))
    return node.get("enum")


def validate(doc_path):
    doc = Doc(doc_path)
    d = doc.data
    try:
        validate_spec(d, cls=OpenAPIV31SpecValidator)
    except Exception as e:  # noqa: BLE001 - any failure is a finding
        bad(f"not valid OpenAPI 3.1: {short(str(e), 600)}")
    if not re.fullmatch(r"3\.1\.\d+", str(d.get("openapi"))):
        bad(f"openapi is {d.get('openapi')!r}, not 3.1.x")
    if d.get("info", {}).get("title") != "Salsa API":
        bad(f"info.title is {d.get('info', {}).get('title')!r}, not 'Salsa API'")
    if [s.get("url") for s in d.get("servers", [])] != ["/api/v1"]:
        bad(f"servers is {short(d.get('servers'))}, not one server with url /api/v1")

    schemes = d.get("components", {}).get("securitySchemes", {})
    # `dpop`, a DPoP-bound access token (RFC 9449), `Authorization: DPoP <token>`, the top-level
    # security. `session`, a browser's sign-in cookie, which only the operations that name it
    # in their own security take. `playback`, a playback grant,
    # `Authorization: Playback <grant>`, which only recording_records, recording_checkpoint and
    # recording_cast take.
    # `files`, a file grant, `Authorization: Files <grant>`, which only the operations on a
    # session's files take. `transfer_key`, a download's own secret in its address, which only
    # session_transfer_data takes.
    # `guacamole`, a sign-in by Guacamole's encrypted JSON, `Authorization: Guacamole
    # <session>`, which only launch_create takes.
    if set(schemes) != {"dpop", "session", "playback", "files", "guacamole", "transfer_key"}:
        bad(f"components.securitySchemes are {sorted(schemes)}, not dpop, session, playback, files, guacamole and transfer_key")
    dpop, session = schemes.get("dpop", {}), schemes.get("session", {})
    if dpop.get("type") != "http" or str(dpop.get("scheme", "")).lower() != "dpop":
        bad("security scheme dpop isn't http DPoP")
    playback = schemes.get("playback", {})
    if playback.get("type") != "http" or str(playback.get("scheme", "")).lower() != "playback":
        bad("security scheme playback isn't http Playback")
    files = schemes.get("files", {})
    if files.get("type") != "http" or str(files.get("scheme", "")).lower() != "files":
        bad("security scheme files isn't http Files")
    key = schemes.get("transfer_key", {})
    if (key.get("type"), key.get("in"), key.get("name")) != ("apiKey", "query", "key"):
        bad("security scheme transfer_key isn't the query parameter key")
    guacamole = schemes.get("guacamole", {})
    if guacamole.get("type") != "http" or str(guacamole.get("scheme", "")).lower() != "guacamole":
        bad("security scheme guacamole isn't http Guacamole")
    if (session.get("type"), session.get("in"), session.get("name")) != ("apiKey", "cookie", "__Host-salsa_session"):
        bad(f"security scheme session isn't the cookie __Host-salsa_session: {short(session)}")
    if d.get("security") != [{"dpop": []}]:
        bad(f"the top-level security is {short(d.get('security'))}, not [{{'dpop': []}}]")

    found = {}
    for template, item in d.get("paths", {}).items():
        for method in METHODS:
            if method in item:
                found[(method, template)] = item[method]
    for key in sorted(set(found) ^ set(OPERATIONS)):
        where = "documented but not in the spec" if key in found else "missing"
        bad(f"{key[0].upper()} {key[1]}: {where}")

    for key, op in found.items():
        if key not in OPERATIONS:
            continue
        op_id, statuses = OPERATIONS[key]
        method, template = key
        if op.get("operationId") != op_id:
            bad(f"{method.upper()} {template}: operationId {op.get('operationId')!r}, not {op_id!r}")
        if not op.get("description"):
            bad(f"{op_id}: no description")
        if op_id in SECURITY:
            if op.get("security") != SECURITY[op_id]:
                bad(f"{op_id}'s security is {short(op.get('security'))}, not {short(SECURITY[op_id])}")
        elif "security" in op:
            bad(f"{op_id} overrides the top-level security")
        codes = set(op.get("responses", {}))
        if codes != {str(s) for s in statuses}:
            bad(f"{op_id} documents {sorted(codes)}, not {sorted(str(s) for s in statuses)}")
        request, required, responses = BODIES[op_id]
        for code in sorted(codes & {str(s) for s in statuses}):
            ptr = pointer("paths", template, method, "responses", code)
            resp, _ = resolve(d, lookup(d, ptr), ptr)
            content = resp.get("content")
            if code == "204":
                if content:
                    bad(f"{op_id} {code}: has content")
                continue
            problem = op_id in PROBLEM and int(code) >= 400
            media = "application/problem+json" if problem else MEDIA.get((op_id, int(code)), "application/json")
            types = media.split(", ")
            if (not isinstance(content, dict) or set(content) != set(types)
                    or any("schema" not in content[t] for t in types)):
                bad(f"{op_id} {code}: content isn't exactly {media} with a schema")
                continue
            if (op_id, int(code)) in MEDIA:
                for t in types:
                    schema = content[t]["schema"]
                    if {k: v for k, v in schema.items() if k != "description"} != {"type": "string", "format": "binary"}:
                        bad(f"{op_id} {code}: the schema of {t} isn't {{type: string, format: binary}}")
                continue
            schema = content[media]["schema"]
            if int(code) >= 400:
                want = "Problem" if problem else "Error"
            else:
                want = responses.get(int(code))
            if want:
                if schema != {"$ref": f"#/components/schemas/{want}"}:
                    bad(f"{op_id} {code}: the schema is {short(schema)}, not a $ref to {want}")
            elif schema.get("type") != "object":
                bad(f"{op_id} {code}: the schema isn't an object")
        body = op.get("requestBody")
        if op_id in BINARY_REQUESTS:
            # A body of bytes, required, of exactly its media types.
            media = BINARY_REQUESTS[op_id]
            content = (body or {}).get("content", {})
            if set(content) != set(media.split(", ")) or any(
                    {k: v for k, v in content[t].get("schema", {}).items() if k != "description"} != {
                        "type": "string", "format": "binary"} for t in content):
                bad(f"{op_id}: the request body isn't {media} with a binary string schema")
            if (body or {}).get("required") is not True:
                bad(f"{op_id}: requestBody.required isn't true")
        elif request is None:
            if body is not None:
                bad(f"{op_id} has a request body")
        elif body is None:
            bad(f"{op_id} has no request body")
        else:
            body, _ = resolve(d, body, pointer("paths", template, method, "requestBody"))
            if bool(body.get("required")) != required:
                bad(f"{op_id}: requestBody.required isn't {str(required).lower()}")
            if body.get("content") != {"application/json": {"schema": {"$ref": f"#/components/schemas/{request}"}}}:
                bad(f"{op_id}: the request body isn't application/json with a $ref to {request}")

    schemas = d.get("components", {}).get("schemas", {})
    for name in sorted((REQUEST_SCHEMAS | RESPONSE_SCHEMAS) - set(schemas)):
        bad(f"components.schemas has no {name}")
    for name, schema in schemas.items():
        try:
            Draft202012Validator.check_schema(schema)
        except SchemaError as e:
            bad(f"components.schemas.{name} isn't a valid JSON Schema 2020-12: {e.message}")

    def closed(name, response):
        def visit(node, ptr):
            if "properties" not in node:
                return
            if node.get("additionalProperties") is not False:
                bad(f"{ptr}: an object with properties needs additionalProperties: false")
            if response and set(node.get("required", [])) != set(node["properties"]):
                bad(f"{ptr}: a response object must require every property (every field is always present)")

        if name in schemas:
            walk(d, schemas[name], pointer("components", "schemas", name), visit, set())

    for name in sorted(REQUEST_SCHEMAS):
        closed(name, False)
    for name in sorted(RESPONSE_SCHEMAS):
        closed(name, True)
    try:
        if set(enum_of(d, "JobResult", "status") or []) != JOB_STATUSES:
            bad(f"JobResult.status's enum isn't exactly {sorted(JOB_STATUSES)}")
        if set(enum_of(d, "Error", "error", "code") or []) != set(CODES) - PROBLEM_ONLY:
            bad(f"Error.error.code's enum isn't exactly {sorted(set(CODES) - PROBLEM_ONLY)}")
        if set(enum_of(d, "Problem", "code") or []) != set(CODES):
            bad(f"Problem.code's enum isn't exactly {sorted(CODES)}")
        if set(enum_of(d, "FileContent", "encoding") or []) != ENCODINGS:
            bad(f"FileContent.encoding's enum isn't exactly {sorted(ENCODINGS)}")
    except (KeyError, IndexError, ValueError) as e:
        bad(f"reading the enums: {e}")
    documented(d)


def documented(d):
    """The document's prose keeps up with its operations and codes. The description's list of
    codes has an entry for each code, with a status the code goes with (`- \\`CODE\\` (STATUS`),
    and says which are problem details' only; the Conventions paragraph names every operation
    under the conventions; and every member of what those operations take and answer has a
    description."""
    text = d.get("info", {}).get("description", "")
    for code, statuses in sorted(CODES.items()):
        entry = re.search(rf"^- `{re.escape(code)}` \((\d+)([^)]*)\)", text, re.MULTILINE)
        if not entry:
            bad(f"info.description's list of codes has no entry `- `{code}` (STATUS…)`")
            continue
        if int(entry.group(1)) not in statuses:
            bad(f"info.description gives {code} the status {entry.group(1)}, not one of {sorted(statuses)}")
        if (code in PROBLEM_ONLY) != ("problem details only" in entry.group(2)):
            bad(f"info.description's entry for {code} must say \"problem details only\" exactly when it is")
    conventions = re.search(r"^\*\*Conventions\.\*\*[^\n]*", text, re.MULTILINE)
    if not conventions:
        bad("info.description has no paragraph **Conventions.**")
    else:
        for op_id in sorted(PROBLEM - set(re.findall(r"`([a-z_]+)`", conventions.group(0)))):
            bad(f"info.description's Conventions paragraph doesn't name {op_id}, which follows them")

    def members(node, ptr):
        for name, sub in node.get("properties", {}).items():
            if not (isinstance(sub, dict) and str(sub.get("description", "")).strip()):
                bad(f"{ptr}/properties/{name}: no description")

    seen = set()
    for op_id, _ in sorted(OPERATIONS.values()):
        if op_id not in PROBLEM:
            continue
        request, _, responses = BODIES[op_id]
        for name in ([request] if request else []) + sorted(set(responses.values())):
            # A schema the document lacks is reported above ("components.schemas has no").
            if name in d.get("components", {}).get("schemas", {}):
                walk(d, {"$ref": f"#/components/schemas/{name}"}, "", members, seen)
    # A DELETE has no create, so its 412 is `stale` alone.
    for (method, template), (op_id, _) in sorted(OPERATIONS.items()):
        ptr = pointer("paths", template, method, "responses", "412")
        if method == "delete" and op_id in PROBLEM:
            try:
                resp, _ = resolve(d, lookup(d, ptr), ptr)
            except (KeyError, IndexError, ValueError):
                continue
            if "`exists`" in resp.get("description", ""):
                bad(f"{op_id}'s 412 offers `exists`, which only a PUT that creates answers")


class Raw(str):
    """A request body sent exactly as written."""


TOKEN = object()
DEV = os.environ.get("SALSA_DEV_BIN") or str(Path(os.environ.get("REPO_ROOT", ".")) / "target/release/salsa-dev")


class FlowError(Exception):
    pass


def auth_headers(agent_file, method, url):
    """One request's DPoP headers: a new token and a fresh proof, from salsa-dev."""
    out = subprocess.run([DEV, "agent", "headers", "--agent-file", str(agent_file), "--method", method, "--url", url],
                         capture_output=True, text=True, timeout=60)
    if out.returncode != 0:
        sys.exit(f"FAIL: salsa-dev agent headers for {method} {url} exited {out.returncode}: {out.stderr.strip()[:300]}")
    headers = {}
    for line in out.stdout.splitlines():
        name, _, value = line.partition(": ")
        headers[name] = value
    return headers


class Server:
    def __init__(self, state):
        state = Path(state)
        self.state = state
        self.agent_file = state / "dev-agent.json"
        api = json.loads(self.agent_file.read_text())
        url = urllib.parse.urlsplit(api["url"])
        self.base = api["url"].rstrip("/")
        self.host, self.port = url.hostname, url.port
        self.ctx = ssl.create_default_context(cafile=str(state / "tls" / "cert.pem"))
        self.exchanges = []

    def call(self, method, path, body=None, auth=TOKEN, origin=None, headers=None):
        headers = dict(headers or {})
        if auth is TOKEN:
            headers.update(auth_headers(self.agent_file, method.upper(), self.base + "/api/v1" + path.split("?", 1)[0]))
        elif auth is not None:
            headers["Authorization"] = auth
        if origin:
            headers["Origin"] = origin
        data = None
        if isinstance(body, bytes):
            # A body of bytes (speech_transcribe's clip): of the Content-Type `headers` give.
            data = body
        elif body is not None:
            data = (body if isinstance(body, str) else json.dumps(body)).encode()
            headers["Content-Type"] = "application/json"
        conn = http.client.HTTPSConnection(self.host, self.port, context=self.ctx, timeout=120)
        try:
            conn.request(method.upper(), "/api/v1" + path, body=data, headers=headers)
            response = conn.getresponse()
            raw = response.read()
            ctype = response.getheader("Content-Type") or ""
            retry_after = response.getheader("Retry-After")
            age = response.getheader("Salsa-Age-Ms")
            status = response.status
        finally:
            conn.close()
        try:
            parsed = json.loads(raw) if raw else None
            is_json = bool(raw)
        except ValueError:
            parsed, is_json = None, False
        ex = {
            "method": method.lower(),
            "path": path,
            "request": data,
            "status": status,
            "type": ctype,
            "raw": raw,
            "json": parsed,
            "is_json": is_json,
            "retry_after": retry_after,
            "age": age,
        }
        self.exchanges.append(ex)
        return ex


def error_of(ex):
    """The error's members, from the envelope's `error` or from problem details."""
    j = ex["json"]
    if isinstance(j, dict) and isinstance(j.get("error"), dict):
        return j["error"]
    if isinstance(j, dict) and "code" in j and "status" in j:
        return {"code": j.get("code"), "message": j.get("detail"), "retryable": j.get("retryable")}
    return {}


def code_of(ex):
    return error_of(ex).get("code")


def where(ex):
    req = "" if ex["request"] is None else " " + short(ex["request"].decode(errors="replace"), 80)
    return f"{ex['method'].upper()} {ex['path'] or '/'}{req} → {ex['status']}"


def judge(doc, ex, seen):
    key = find_op(ex["method"], ex["path"])
    if key is None:
        if ex["status"] != 404 or code_of(ex) != "not_found":
            bad(f"{where(ex)}: an undocumented route must be 404 not_found; got {short(ex['raw'].decode(errors='replace'))}")
        return
    op_id = OPERATIONS[key][0]
    op = doc.op(key)
    if op is None:
        return  # reported by `validate`
    seen.setdefault(op_id, set()).add(ex["status"])
    if str(ex["status"]) not in op.get("responses", {}):
        bad(f"{where(ex)}: {op_id} doesn't document {ex['status']}")
        return
    if ex["status"] == 204:
        if ex["raw"]:
            bad(f"{where(ex)}: a 204 with a body")
        return
    media = "application/problem+json" if op_id in PROBLEM and ex["status"] >= 400 else "application/json"
    binary = MEDIA.get((op_id, ex["status"]))
    if binary is not None:
        if ex["type"].split(";")[0].strip() not in binary.split(", "):
            bad(f"{where(ex)}: Content-Type {ex['type']!r}, not {binary}")
        return
    if not ex["type"].split(";")[0].strip() == media:
        bad(f"{where(ex)}: Content-Type {ex['type']!r}, not {media}")
    if not ex["is_json"]:
        bad(f"{where(ex)}: the body isn't JSON: {short(ex['raw'].decode(errors='replace'))}")
        return
    ptr = doc.response_schema_ptr(key, ex["status"])
    if ptr is None:
        bad(f"{where(ex)}: {op_id}'s {ex['status']} response has no schema")
        return
    for error in list(doc.validator(ptr).iter_errors(ex["json"]))[:3]:
        at = "/".join(str(p) for p in error.absolute_path) or "the body"
        bad(f"{where(ex)}: the response doesn't match the schema at {at}: {short(error.message, 200)}")
    if ex["status"] >= 400:
        code = code_of(ex)
        if ex["status"] not in CODES.get(code or "", set()):
            bad(f"{where(ex)}: error code {code!r} doesn't go with HTTP {ex['status']}")
        elif error_of(ex).get("retryable") is not (code in RETRYABLE):
            bad(f"{where(ex)}: retryable must be true exactly for {' and '.join(sorted(RETRYABLE))}")
        elif op_id in PROBLEM and ex["json"].get("status") != ex["status"]:
            bad(f"{where(ex)}: the problem's status {ex['json'].get('status')!r} isn't the response's")


def corpus():
    """(method, path, body) for the agreement check. Bodies are JSON values, or Raw text."""
    a = lambda n, c="a": c * n  # noqa: E731
    env64 = {f"V{i}": "x" for i in range(64)}
    env65 = {f"V{i}": "x" for i in range(65)}
    sessions = [
        {"target": "no-such-target"}, {}, {"target": 5}, {"target": None}, {"target": ""},
        {"target": "no-such-target", "bogus": 1}, {"target": "no-such-target", "open_key": "cli:dev-ssh"},
        {"target": "no-such-target", "open_key": ""}, {"target": "no-such-target", "open_key": a(128)},
        {"target": "no-such-target", "open_key": a(129)}, {"target": "no-such-target", "open_key": "a b"},
        {"target": "no-such-target", "open_key": "é"}, {"target": "no-such-target", "open_key": None},
        {"target": "no-such-target", "idle_ttl_ms": 999}, {"target": "no-such-target", "idle_ttl_ms": 1000},
        # The image profile.
        {"target": "no-such-target", "image": {"width": 800, "height": 600}},
        {"target": "no-such-target", "image": {"width": 200, "height": 2000}},
        {"target": "no-such-target", "image": {"width": 199, "height": 600}},
        {"target": "no-such-target", "image": {"width": 800, "height": 2001}},
        {"target": "no-such-target", "image": {"width": 800}}, {"target": "no-such-target", "image": None},
        {"target": "no-such-target", "image": {"width": 800, "height": 600, "depth": 24}},
        {"target": "no-such-target", "image": "800x600"},
        {"target": "no-such-target", "idle_ttl_ms": 86400000}, {"target": "no-such-target", "idle_ttl_ms": 86400001},
        {"target": "no-such-target", "idle_ttl_ms": None}, {"target": "no-such-target", "idle_ttl_ms": -1},
        {"target": "no-such-target", "idle_ttl_ms": 1.5}, {"target": "no-such-target", "idle_ttl_ms": "1000"},
        Raw("nope"), Raw(""), Raw("null"), Raw("[]"),
    ]
    run = [
        {"cmd": "true"}, {}, {"cmd": ""}, {"cmd": 5}, {"cmd": None}, {"cmd": "a\u0000b"},
        {"cmd": a(65536)}, {"cmd": a(65537)},
        {"cmd": "x", "workdir": ""}, {"cmd": "x", "workdir": a(4096)}, {"cmd": "x", "workdir": a(4097)},
        {"cmd": "x", "workdir": None}, {"cmd": "x", "workdir": "a\u0000"}, {"cmd": "x", "workdir": 5},
        {"cmd": "x", "env": None}, {"cmd": "x", "env": {}}, {"cmd": "x", "env": {"A": "b"}},
        {"cmd": "x", "env": {"_x9": "b"}}, {"cmd": "x", "env": {"1X": "b"}}, {"cmd": "x", "env": {"A-B": "b"}},
        {"cmd": "x", "env": {"A": 5}}, {"cmd": "x", "env": {"A": None}}, {"cmd": "x", "env": {"A": a(32768)}},
        {"cmd": "x", "env": {"A": a(32769)}}, {"cmd": "x", "env": {"A": "a\u0000"}}, {"cmd": "x", "env": env64},
        {"cmd": "x", "env": env65}, {"cmd": "x", "env": []}, {"cmd": "x", "env": {"A" + a(127): "b"}},
        {"cmd": "x", "env": {"A" + a(128): "b"}},
        {"cmd": "x", "login": True}, {"cmd": "x", "login": False}, {"cmd": "x", "login": None},
        {"cmd": "x", "login": "yes"},
        {"cmd": "x", "shell": "/bin/bash"}, {"cmd": "x", "shell": "bin/sh"}, {"cmd": "x", "shell": ""},
        {"cmd": "x", "shell": "/" + a(4095)}, {"cmd": "x", "shell": "/" + a(4096)},
        {"cmd": "x", "shell": "/bin/\u0000"}, {"cmd": "x", "shell": None},
        {"cmd": "x", "tty": True}, {"cmd": "x", "tty": False}, {"cmd": "x", "tty": None}, {"cmd": "x", "tty": "yes"},
        {"cmd": "x", "tty": True, "cols": 20}, {"cmd": "x", "tty": True, "cols": 19},
        {"cmd": "x", "tty": True, "cols": 500}, {"cmd": "x", "tty": True, "cols": 501},
        {"cmd": "x", "tty": True, "rows": 5}, {"cmd": "x", "tty": True, "rows": 4},
        {"cmd": "x", "tty": True, "rows": 200}, {"cmd": "x", "tty": True, "rows": 201},
        {"cmd": "x", "tty": True, "cols": 80.5}, {"cmd": "x", "cols": 80}, {"cmd": "x", "tty": False, "rows": 24},
        {"cmd": "x", "tty": False, "cols": None}, {"cmd": "x", "tty": True, "cols": None, "rows": None},
        {"cmd": "x", "view": "stream"}, {"cmd": "x", "view": "screen"}, {"cmd": "x", "tty": True, "view": "screen"},
        {"cmd": "x", "tty": False, "view": "screen"}, {"cmd": "x", "view": "text"}, {"cmd": "x", "view": None},
        {"cmd": "x", "stdin": True}, {"cmd": "x", "stdin": False}, {"cmd": "x", "stdin": None}, {"cmd": "x", "stdin": 1},
        {"cmd": "x", "yield_ms": 0}, {"cmd": "x", "yield_ms": 300000}, {"cmd": "x", "yield_ms": 300001},
        {"cmd": "x", "yield_ms": -1}, {"cmd": "x", "yield_ms": 1.5}, {"cmd": "x", "yield_ms": None},
        {"cmd": "x", "timeout_ms": 999}, {"cmd": "x", "timeout_ms": 1000}, {"cmd": "x", "timeout_ms": 86400000},
        {"cmd": "x", "timeout_ms": 86400001}, {"cmd": "x", "timeout_ms": None},
        {"cmd": "x", "max_output_tokens": 0}, {"cmd": "x", "max_output_tokens": 1},
        {"cmd": "x", "max_output_tokens": 50000}, {"cmd": "x", "max_output_tokens": 50001},
        {"cmd": "x", "max_output_tokens": None},
        {"cmd": "x", "justification": a(1000, "é")}, {"cmd": "x", "justification": a(1001, "é")},
        {"cmd": "x", "justification": None}, {"cmd": "x", "justification": 5},
        {"cmd": "x", "sudo": True}, {"cmd": "x", "sudo": False}, {"cmd": "x", "sudo": None},
        {"cmd": "x", "sudo": "yes"}, {"cmd": "x", "sudo": True, "sudo_secret_ref": "dev-sudo"},
        {"cmd": "x", "sudo_secret_ref": "dev-sudo"}, {"cmd": "x", "sudo": False, "sudo_secret_ref": "dev-sudo"},
        {"cmd": "x", "sudo": True, "sudo_secret_ref": None}, {"cmd": "x", "sudo": True, "sudo_secret_ref": ""},
        {"cmd": "x", "sudo": True, "sudo_secret_ref": "Dev"}, {"cmd": "x", "sudo": True, "sudo_secret_ref": "a b"},
        {"cmd": "x", "sudo": True, "sudo_secret_ref": "0._-z"}, {"cmd": "x", "sudo": True, "sudo_secret_ref": "-a"},
        {"cmd": "x", "sudo": True, "sudo_secret_ref": a(63)}, {"cmd": "x", "sudo": True, "sudo_secret_ref": a(64)},
        {"cmd": "x", "sudo": True, "sudo_secret_ref": 5}, {"cmd": "x", "sudo": True, "tty": True},
        {"cmd": "x", "sudo": True, "stdin": True}, {"cmd": "x", "sudo": True, "tty": False, "stdin": False},
        {"cmd": "x", "sudo": True, "tty": None, "stdin": None, "sudo_secret_ref": "s"},
        {"cmd": "x", "bogus": 1}, Raw("nope"), Raw(""), Raw("null"), Raw("[]"),
        {"cmd": "x", "workdir": "d", "env": {"A": "b"}, "login": False, "shell": "/bin/sh", "tty": True,
         "cols": 100, "rows": 30, "view": "screen", "stdin": True, "yield_ms": 1, "timeout_ms": 1000,
         "max_output_tokens": 10, "justification": "why"},
    ]
    signals = ["INT", "TERM", "KILL", "HUP", "QUIT", "USR1", "USR2", "STOP", "CONT"]
    write = [
        Raw(""), {}, Raw("null"), Raw("[]"), Raw("nope"), {"bogus": 1},
        {"chars": ""}, {"chars": "x"}, {"chars": a(65536)}, {"chars": a(65537)}, {"chars": None},
        {"chars": 5}, {"chars": "\u0000"},
        {"eof": True}, {"eof": False}, {"eof": None}, {"eof": "yes"},
        *({"signal": s} for s in signals), {"signal": "SIGINT"}, {"signal": "int"}, {"signal": ""},
        {"signal": None}, {"signal": 9},
        {"offset": 0}, {"offset": 5}, {"offset": -1}, {"offset": 1.5}, {"offset": None}, {"offset": "5"},
        {"yield_ms": 0}, {"yield_ms": 300000}, {"yield_ms": 300001}, {"yield_ms": -1}, {"yield_ms": None},
        {"max_output_tokens": 0}, {"max_output_tokens": 1}, {"max_output_tokens": 50000},
        {"max_output_tokens": 50001}, {"max_output_tokens": None},
        {"view": "stream"}, {"view": "screen"}, {"view": "screen", "offset": 0},
        {"view": "screen", "offset": None}, {"view": "stream", "offset": 5}, {"view": "text"}, {"view": None},
        {"chars": "x", "eof": False, "signal": "INT", "offset": 0, "view": "stream", "yield_ms": 0,
         "max_output_tokens": 5},
    ]
    p, sha = "/tmp/x", "0" * 64
    fs_read = [
        {"path": p}, {}, {"path": ""}, {"path": "tmp/x"}, {"path": "~/x"}, {"path": 5}, {"path": None},
        {"path": "/a\u0000b"}, {"path": "/" + a(4095)}, {"path": "/" + a(4096)}, {"path": "/"},
        {"path": p, "offset": 0}, {"path": p, "offset": 5}, {"path": p, "offset": -1}, {"path": p, "offset": 1.5},
        {"path": p, "offset": None}, {"path": p, "offset": "5"},
        {"path": p, "limit": 0}, {"path": p, "limit": 1048576}, {"path": p, "limit": 1048577},
        {"path": p, "limit": -1}, {"path": p, "limit": None}, {"path": p, "limit": "5"},
        {"path": p, "offset": 3, "limit": 7}, {"path": p, "bogus": 1}, Raw("nope"), Raw(""), Raw("null"), Raw("[]"),
    ]
    edit = {"old_string": "a", "new_string": "b"}
    b64_3mib = "QUFB" * 1048576  # 4,194,304 characters: exactly 3 MiB once decoded
    fs_write = [
        {"path": p, "if_match": "absent", "content": "x"}, {}, {"path": p}, {"path": p, "if_match": sha},
        {"path": p, "content": "x"}, {"path": p, "if_match": sha, "content": "x"},
        {"path": p, "if_match": "0" * 63, "content": "x"}, {"path": p, "if_match": "0" * 65, "content": "x"},
        {"path": p, "if_match": "A" * 64, "content": "x"}, {"path": p, "if_match": "ABSENT", "content": "x"},
        {"path": p, "if_match": None, "content": "x"}, {"path": p, "if_match": 5, "content": "x"},
        {"path": "tmp/x", "if_match": "absent", "content": "x"}, {"path": "", "if_match": "absent", "content": "x"},
        {"path": "/" + a(4095), "if_match": "absent", "content": "x"},
        {"path": "/" + a(4096), "if_match": "absent", "content": "x"},
        {"path": "/a\u0000b", "if_match": "absent", "content": "x"},
        {"path": p, "if_match": "absent", "content": ""}, {"path": p, "if_match": "absent", "content": None},
        {"path": p, "if_match": "absent", "content": 5}, {"path": p, "if_match": "absent", "content": "a\u0000b"},
        {"path": p, "if_match": "absent", "content": a(3145728)},
        {"path": p, "if_match": "absent", "content": a(3145729)},
        {"path": p, "if_match": "absent", "content": "x", "encoding": "utf-8"},
        {"path": p, "if_match": "absent", "content": "x", "encoding": None},
        {"path": p, "if_match": "absent", "content": "x", "encoding": "latin1"},
        {"path": p, "if_match": "absent", "content": "AAEC", "encoding": "base64"},
        {"path": p, "if_match": "absent", "content": "AAE=", "encoding": "base64"},
        {"path": p, "if_match": "absent", "content": "AA==", "encoding": "base64"},
        {"path": p, "if_match": "absent", "content": "", "encoding": "base64"},
        {"path": p, "if_match": "absent", "content": "AAE", "encoding": "base64"},
        {"path": p, "if_match": "absent", "content": "AA E", "encoding": "base64"},
        {"path": p, "if_match": "absent", "content": "AA-_", "encoding": "base64"},
        {"path": p, "if_match": "absent", "content": "AAEC\n", "encoding": "base64"},
        {"path": p, "if_match": "absent", "content": "A===", "encoding": "base64"},
        {"path": p, "if_match": "absent", "content": b64_3mib, "encoding": "base64"},
        {"path": p, "if_match": "absent", "content": b64_3mib + "QQ==", "encoding": "base64"},
        {"path": p, "if_match": "absent", "encoding": "base64"}, {"path": p, "if_match": sha, "encoding": "utf-8"},
        {"path": p, "if_match": sha, "edit": edit},
        {"path": p, "if_match": sha, "edit": {**edit, "replace_all": True}},
        {"path": p, "if_match": sha, "edit": {**edit, "replace_all": False}},
        {"path": p, "if_match": sha, "edit": {**edit, "replace_all": None}},
        {"path": p, "if_match": sha, "edit": {**edit, "replace_all": "yes"}},
        {"path": p, "if_match": sha, "edit": {"old_string": "", "new_string": "b"}},
        {"path": p, "if_match": sha, "edit": {"old_string": "a", "new_string": ""}},
        {"path": p, "if_match": sha, "edit": {"old_string": "a"}}, {"path": p, "if_match": sha, "edit": {"new_string": "b"}},
        {"path": p, "if_match": sha, "edit": {"old_string": None, "new_string": "b"}},
        {"path": p, "if_match": sha, "edit": {"old_string": "a", "new_string": None}},
        {"path": p, "if_match": sha, "edit": {"old_string": 5, "new_string": "b"}},
        {"path": p, "if_match": sha, "edit": {**edit, "bogus": 1}},
        {"path": p, "if_match": sha, "edit": {"old_string": a(1048576), "new_string": a(1048576, "b")}},
        {"path": p, "if_match": sha, "edit": {"old_string": a(1048577), "new_string": "b"}},
        {"path": p, "if_match": sha, "edit": {"old_string": "a", "new_string": a(1048577, "b")}},
        {"path": p, "if_match": sha, "edit": None}, {"path": p, "if_match": sha, "edit": "a"},
        {"path": p, "if_match": sha, "edit": edit, "content": "x"}, {"path": p, "if_match": sha, "edit": edit, "content": None},
        {"path": p, "if_match": sha, "edit": None, "content": "x"},
        {"path": p, "if_match": "absent", "edit": edit}, {"path": p, "if_match": sha, "edit": edit, "encoding": "utf-8"},
        {"path": p, "if_match": sha, "edit": edit, "encoding": None},
        {"path": p, "if_match": "absent", "content": "x", "bogus": 1}, Raw("nope"), Raw(""), Raw("null"), Raw("[]"),
    ]
    # observe's and act's bodies. Only their shape is checked before the handle: every one the
    # document accepts is 410 on H0.
    region = {"x": 0, "y": 0, "width": 1, "height": 1}
    observe = [
        {}, {"space": "image"}, {"space": "screen"}, {"space": "norm1000"}, {"space": "pixels"}, {"space": None},
        {"space": 5}, {"region": region}, {"region": {**region, "width": 0}}, {"region": {**region, "x": -1}},
        {"region": {"x": 0, "y": 0, "width": 1}}, {"region": {**region, "z": 1}}, {"region": None}, {"region": "all"},
        {"region": {"x": 8191, "y": 8191, "width": 8192, "height": 8192}}, {"region": {**region, "x": 8192}},
        {"region": {**region, "height": 8193}}, {"if_changed_since": 0}, {"if_changed_since": 5},
        {"if_changed_since": -1}, {"if_changed_since": 1.5}, {"if_changed_since": "5"}, {"if_changed_since": None},
        {"max_bytes": 16384}, {"max_bytes": 3145728}, {"max_bytes": 16383}, {"max_bytes": 3145729},
        {"max_bytes": None}, {"draw_cursor": True}, {"draw_cursor": False}, {"draw_cursor": None},
        {"draw_cursor": "yes"}, {"bogus": 1}, Raw(""), Raw("nope"), Raw("null"), Raw("[]"),
    ]
    mv = {"type": "move", "x": 1, "y": 1}
    path2 = [{"x": 0, "y": 0}, {"x": 5, "y": 5}]
    act = [
        {"actions": [mv]}, {}, {"actions": []}, {"actions": None}, {"actions": mv}, {"actions": [mv] * 32},
        {"actions": [mv] * 33}, {"actions": [{"type": "fly"}]}, {"actions": [{}]}, {"actions": [{"type": None}]},
        {"actions": [{"type": "click"}]}, {"actions": [{"type": "click", "button": "left", "count": 3}]},
        {"actions": [{"type": "click", "count": 4}]}, {"actions": [{"type": "click", "count": 0}]},
        {"actions": [{"type": "click", "button": "back"}]}, {"actions": [{"type": "click", "x": None, "y": None}]},
        {"actions": [{"type": "move", "x": -1, "y": 0}]}, {"actions": [{"type": "move", "x": 8192, "y": 0}]},
        {"actions": [{"type": "move", "x": 1.5, "y": 0}]}, {"actions": [{"type": "move", "x": "1", "y": 0}]},
        {"actions": [{"type": "drag", "path": path2}]}, {"actions": [{"type": "drag", "path": path2[:1]}]},
        {"actions": [{"type": "drag", "path": [{"x": 0}, {"x": 5, "y": 5}]}]},
        {"actions": [{"type": "drag", "path": [{"x": 0, "y": 0}] * 64}]},
        {"actions": [{"type": "drag", "path": [{"x": 0, "y": 0}] * 65}]},
        {"actions": [{"type": "drag", "path": [{"x": 0, "y": 0, "z": 1}, {"x": 5, "y": 5}]}]},
        {"actions": [{"type": "drag", "path": path2, "dwell_ms": 1000}]},
        {"actions": [{"type": "drag", "path": path2, "dwell_ms": 1001}]},
        {"actions": [{"type": "scroll", "dy": 20}]}, {"actions": [{"type": "scroll", "dy": 21}]},
        {"actions": [{"type": "scroll", "dx": -20}]}, {"actions": [{"type": "scroll", "dx": -21}]},
        {"actions": [{"type": "key", "keys": "ctrl+c"}]}, {"actions": [{"type": "key", "keys": ""}]},
        {"actions": [{"type": "key", "keys": a(64)}]}, {"actions": [{"type": "key", "keys": a(65)}]},
        {"actions": [{"type": "key_down", "key": "shift"}]}, {"actions": [{"type": "key_up", "key": a(16)}]},
        {"actions": [{"type": "key_down", "key": a(17)}]}, {"actions": [{"type": "type", "text": "hi"}]},
        {"actions": [{"type": "type", "text": ""}]}, {"actions": [{"type": "type", "text": a(4096)}]},
        {"actions": [{"type": "type", "text": a(4097)}]}, {"actions": [{"type": "type", "text": "é" * 4096}]},
        {"actions": [{"type": "wait", "ms": 0}]}, {"actions": [{"type": "wait", "ms": 10000}]},
        {"actions": [{"type": "wait", "ms": 10001}]}, {"actions": [{"type": "wait", "ms": -1}]},
        {"actions": [{"type": "click", "bogus": 1}]}, {"actions": [mv], "space": "screen"},
        {"actions": [mv], "space": "pixels"}, {"actions": [mv], "space": None}, {"actions": [mv], "return": "none"},
        {"actions": [mv], "return": "crop"}, {"actions": [mv], "return": "all"}, {"actions": [mv], "return": None},
        {"actions": [mv], "justification": "why"}, {"actions": [mv], "justification": a(1000)},
        {"actions": [mv], "justification": a(1001)}, {"actions": [mv], "step": "0.0.1"},
        {"actions": [mv], "bogus": 1}, Raw(""), Raw("nope"), Raw("null"), Raw("[]"),
    ]
    # A wait's and a request for a person's bodies, all checked before the handle.
    wait = [
        {}, {"timeout_ms": 0}, {"timeout_ms": 300000}, {"timeout_ms": 300001}, {"timeout_ms": -1},
        {"timeout_ms": 1.5}, {"timeout_ms": "5"}, {"timeout_ms": None}, {"bogus": 1}, Raw(""), Raw("nope"),
        Raw("null"), Raw("[]"),
    ]
    human = {"kind": "login", "reason": "Sign in"}
    humans = [
        human, {**human, "kind": "2fa"}, {**human, "kind": "captcha"}, {**human, "kind": "approval"},
        {**human, "kind": "other"}, {**human, "kind": "sms"}, {**human, "kind": None}, {**human, "kind": 5},
        {**human, "reason": a(500)}, {**human, "reason": a(501)}, {**human, "reason": ""},
        {**human, "reason": None}, {**human, "timeout_ms": 10000}, {**human, "timeout_ms": 3600000},
        {**human, "timeout_ms": 9999}, {**human, "timeout_ms": 3600001}, {**human, "timeout_ms": "10000"},
        {**human, "timeout_ms": None}, {"kind": "login"}, {"reason": "Sign in"}, {**human, "bogus": 1}, {},
        Raw(""), Raw("nope"), Raw("null"), Raw("[]"),
    ]
    # annotate's bodies, all checked before the handle.
    pt = {"type": "point", "at": {"x": 1, "y": 2}}
    bx = {"type": "box", "rect": {"x": 1, "y": 2, "width": 3, "height": 4}}
    note = {"type": "note", "at": {"x": 1, "y": 2}, "text": "Click <b>here</b>\nthen wait"}
    marks = [
        {"marks": [pt]}, {"marks": [bx, {**bx, "type": "circle"}, note]}, {"clear": True},
        {"clear": True, "marks": None}, {"clear": True, "marks": []}, {"clear": False}, {"marks": []}, {},
        {"marks": [pt] * 16}, {"marks": [pt] * 17}, {"marks": [{**pt, "label": "Sign in"}]},
        {"marks": [{**pt, "label": a(64)}]}, {"marks": [{**pt, "label": a(65)}]}, {"marks": [{**pt, "label": ""}]},
{"marks": [{**note, "text": a(280)}]},
        {"marks": [{**note, "text": a(281)}]}, {"marks": [{**note, "text": ""}]},
{"marks": [{**note, "text": None}]},
        {"marks": [{"type": "note", "at": {"x": 1, "y": 2}}]}, {"marks": [{**pt, "text": "x"}]},
        {"marks": [{**pt, "text": None}]}, {"marks": [{**pt, "rect": bx["rect"]}]},
        {"marks": [{**bx, "at": pt["at"]}]}, {"marks": [{"type": "box", "at": {"x": 1, "y": 2}}]},
        {"marks": [{"type": "point", "rect": bx["rect"]}]}, {"marks": [{"type": "circle"}]},
        {"marks": [{"type": "arrow", "at": {"x": 1, "y": 2}}]}, {"marks": [{"at": {"x": 1, "y": 2}}]},
        {"marks": [{**pt, "at": {"x": -1, "y": 0}}]}, {"marks": [{**pt, "at": {"x": 1}}]},
        {"marks": [{**pt, "at": {"x": 1, "y": 2, "z": 3}}]},
        {"marks": [{**bx, "rect": {"x": 0, "y": 0, "width": 0, "height": 1}}]},
        {"marks": [{**bx, "rect": {"x": 0, "y": 0, "width": 8192, "height": 8192}}]},
        {"marks": [pt], "space": "screen"}, {"marks": [pt], "space": "norm1000"}, {"marks": [pt], "space": None},
        {"marks": [pt], "space": "pixels"}, {"marks": [pt], "ttl_ms": 1}, {"marks": [pt], "ttl_ms": 600000},
        {"marks": [pt], "ttl_ms": 0}, {"marks": [pt], "ttl_ms": 600001}, {"marks": [pt], "ttl_ms": 1.5},
        {"marks": [pt], "ttl_ms": None}, {"marks": [pt], "clear": None}, {"marks": [pt], "clear": "yes"},
        {"marks": [{**pt, "bogus": 1}]}, {"marks": [pt], "bogus": 1}, {"marks": pt},
        Raw(""), Raw("nope"), Raw("null"), Raw("[]"),
    ]
    # Registrations. The server's [sandboxes] lists the domain *.sbx.invalid alone, so the valid
    # bodies here name a host under it; rules the schema can't say (a field for the other kind, a TTL
    # over max_ttl_s) stay out of the corpus, and are the sandbox targets' own checks.
    vnc = {"name": "sbx-corpus", "kind": "vnc", "url": "wss://a.sbx.invalid/websockify"}
    ssh = {"name": "sbx-corpus", "kind": "ssh", "url": "wss://a.sbx.invalid/", "user": "u",
           "host_key_sha256": "SHA256:" + "A" * 43}
    targets = [
        vnc, ssh, {**vnc, "ttl_ms": 10000}, {**vnc, "cert_sha256": "0" * 64}, {**vnc, "headers": {"x-h": "value"}},
        {**vnc, "password": "pw"}, {}, {**vnc, "name": "box-1"}, {**vnc, "kind": "rdp"}, {**vnc, "url": 5},
        {**vnc, "url": "ws://a.sbx.invalid/"}, {**vnc, "ttl_ms": 9999}, {**vnc, "ttl_ms": "10000"},
        {**vnc, "bogus": 1}, {**vnc, "headers": "x"}, {**vnc, "cert_sha256": "zz"}, {k: v for k, v in vnc.items() if k != "url"},
        Raw(""), Raw("nope"), Raw("null"), Raw("[]"),
    ]
    # Embed tickets' two shapes. A target is dev-ssh (minted) or unknown, and a resume names no
    # session, so each body the document accepts is 200 or 404 (only ASCII: a user is bytes);
    # Or 403, a role the dev principal can't grant (it has none).
    opn = {"target": "dev-ssh", "user": "u@openapi", "jwk": JWK}
    rsm = {"resume": "s-openapi", "viewer": "v-openapi", "user": "u@openapi", "jwk": JWK}
    embed = [
        opn, rsm, {**opn, "target": a(128)}, {**opn, "target": a(129)}, {**opn, "target": ""},
        {**opn, "target": None}, {**opn, "user": a(128)}, {**opn, "user": a(129)}, {**opn, "user": ""},
        {**opn, "user": "a\u0000"}, {**opn, "user": "a\u007f"}, {**opn, "user": "a\u0085"}, {**opn, "user": 5},
        {k: v for k, v in opn.items() if k != "user"}, {k: v for k, v in opn.items() if k != "jwk"},
        {**opn, "jwk": {**JWK, "d": JWK["x"]}}, {**opn, "jwk": {**JWK, "crv": "P-384"}},
        {**opn, "jwk": {**JWK, "x": JWK["x"][:42]}}, {**opn, "jwk": None}, {**opn, "bogus": 1},
        {**rsm, "viewer": a(128)}, {**rsm, "viewer": ""}, {**rsm, "resume": a(129)},
        {k: v for k, v in rsm.items() if k != "viewer"}, {**rsm, "target": "dev-ssh"}, {},
        {**opn, "role": "ops"}, {**rsm, "role": "ops-2"}, {**opn, "role": "Ops"}, {**opn, "role": ""},
        {**opn, "role": "-ops"}, {**opn, "role": "a" * 64}, {**opn, "role": 5}, {**opn, "role": None},
        Raw(""), Raw("nope"), Raw("null"), Raw("[]"),
    ]
    # A launch's three shapes, and a redeem. A launch for dev-ssh is 200, an unknown target or a
    # join or resume of no session 404; a redeem's code is never one issued, so 401.
    launches = [
        {"target": "dev-ssh"}, {"target": "no-such-target"}, {"join": "s-openapi"},
        {"resume": "s-openapi", "viewer": "v-openapi"}, {"target": a(128)}, {"target": a(129)}, {"target": ""},
        {"target": None}, {"target": 5}, {"join": ""}, {"resume": "s-openapi"}, {"viewer": "v-openapi"},
        {"target": "dev-ssh", "join": "s-openapi"}, {"target": "dev-ssh", "bogus": 1}, {},
        Raw(""), Raw("nope"), Raw("null"), Raw("[]"),
    ]
    redeems = [
        {"code": "c-openapi", "jwk": JWK}, {"code": a(128), "jwk": JWK}, {"code": a(129), "jwk": JWK},
        {"code": "", "jwk": JWK}, {"code": 5, "jwk": JWK}, {"code": "c-openapi"}, {"jwk": JWK},
        {"code": "c-openapi", "jwk": {**JWK, "crv": "P-384"}}, {"code": "c-openapi", "jwk": {**JWK, "d": JWK["x"]}},
        {"code": "c-openapi", "jwk": None}, {"code": "c-openapi", "jwk": JWK, "bogus": 1}, {},
        Raw(""), Raw("nope"), Raw("null"), Raw("[]"),
    ]
    return (
        [("post", "/sessions", b) for b in sessions]
        + [("post", f"/sessions/{H0}/jobs", b) for b in run]
        + [("post", f"/sessions/{H0}/jobs/{J0}", b) for b in write]
        + [("post", f"/sessions/{H0}/fs/read", b) for b in fs_read]
        + [("post", f"/sessions/{H0}/fs/write", b) for b in fs_write]
        + [("post", f"/sessions/{H0}/observe", b) for b in observe]
        + [("post", f"/sessions/{H0}/act", b) for b in act]
        + [("post", f"/sessions/{H0}/wait", b) for b in wait]
        + [("post", f"/sessions/{H0}/request-human", b) for b in humans]
        + [("post", f"/sessions/{H0}/annotate", b) for b in marks]
        + [("post", "/targets", b) for b in targets]
        + [("post", "/embed/tickets", b) for b in embed]
        + [("post", "/launches", b) for b in launches]
        + [("post", "/tickets", b) for b in redeems]
    )


# What the server answers to a body it accepts in the corpus: an unknown target, or an unknown
# handle (requests are validated before the handle is looked up).
ACCEPTED = {"session_open": 404, "shell_run": 410, "shell_write": 410, "fs_read": 410, "fs_write": 410,
            "observe": 410, "act": 410, "wait_event": 410, "request_human": 410, "annotate": 410,
            # A registration is new (201), then the same name again replaces it (200).
            "target_register": {200, 201},
            # A ticket for dev-ssh (200); an unknown target, or a resume of no session (404).
            "embed_ticket": {200, 403, 404},
            # A launch of dev-ssh (200), of an unknown target or of no session (404); a redeem of a
            # code never issued (401).
            "launch_create": {200, 404}, "ticket_redeem": 401}


def agreement(doc, server):
    for method, path, body in corpus():
        key = find_op(method, path)
        assert key is not None, path
        op_id = OPERATIONS[key][0]
        ptr, required = doc.request_schema(key)
        if ptr is None:
            continue  # reported by `validate`
        text = body if isinstance(body, Raw) else json.dumps(body)
        if text == "":
            valid = not required
        else:
            try:
                valid = doc.validator(ptr).is_valid(json.loads(text))
            except ValueError:
                valid = False
        ex = server.call(method, path, body, auth=None if op_id in NO_TOKEN else TOKEN)
        rejected = ex["status"] == 400 and code_of(ex) == "invalid_request"
        if valid and rejected:
            bad(f"{op_id}: the document accepts {short(text)}, but the server rejected it: {short(ex['raw'].decode(errors='replace'))}")
        elif not valid and not rejected:
            bad(f"{op_id}: the document rejects {short(text)}, but the server answered {ex['status']} {code_of(ex)}")
        elif valid and ex["status"] not in (ACCEPTED[op_id] if isinstance(ACCEPTED[op_id], set) else {ACCEPTED[op_id]}):
            bad(f"{op_id}: {short(text)} got {ex['status']} {code_of(ex)}, not {ACCEPTED[op_id]}")


def routes(server):
    dummy = {"handle": H0, "job": J0, "name": "sbx-none", "id": U0, "approval": "ap-000000000000000000000000",
             "path": "sbx-none", "chat": "slack", "template": "sbx-none", "offer": "drive-1",
             "transfer": "t-" + "0" * 24, "file": "0"}
    for template in sorted({t for (_, t) in OPERATIONS}):
        path = template.format(**dummy)
        for method in METHODS:
            server.call(method, path, Raw("{}") if method in ("post", "put", "patch") else None)
    for path in ("", "/", "/session", "/sessions/", f"/sessions/{H0}/jobs/{J0}/x", "/openapi.yaml"):
        server.call("get", path)


def auth(server):
    dummy = {"handle": H0, "job": J0, "name": "sbx-none", "id": U0, "approval": "ap-000000000000000000000000",
             "path": "sbx-none", "chat": "slack", "template": "sbx-none", "offer": "drive-1",
             "transfer": "t-" + "0" * 24, "file": "0"}
    for (method, template) in OPERATIONS:
        path = template.format(**dummy)
        body = Raw("{}") if method == "post" else None
        op_id = OPERATIONS[(method, template)][0]
        # Without an Authorization header, --dev's browser is the dev user where an operation
        # takes the session scheme, and the redeem takes none; a header that isn't a valid
        # DPoP token is refused everywhere.
        takes_none = op_id in SECURITY and ({"session": []} in SECURITY[op_id] or not SECURITY[op_id])
        for header in (() if takes_none else (None,)) + ("Bearer " + "0" * 64, "Basic Zm9vOmJhcg=="):
            ex = server.call(method, path, body, auth=header)
            if ex["status"] != 401 or code_of(ex) != "unauthenticated":
                bad(f"{where(ex)} with Authorization {header!r}: want 401 unauthenticated")
        ex = server.call(method, path, body, origin="https://evil.example")
        if ex["status"] != 403 or code_of(ex) != "forbidden":
            bad(f"{where(ex)} with a foreign Origin: want 403 forbidden")


def expect(ex, status):
    if ex["status"] != status:
        raise FlowError(f"{where(ex)}: want {status}; got {short(ex['raw'].decode(errors='replace'), 300)}")
    return ex["json"]


def flows(server, doc):
    s = server
    served = expect(s.call("get", "/openapi.json"), 200)
    if served != doc.data:
        bad("GET /openapi.json isn't the document in the repository")
    expect(s.call("get", "/sessions"), 200)
    expect(s.call("post", "/sessions", {"target": "dev-ssh", "open_key": "a" * 300_000}), 413)
    opened = expect(s.call("post", "/sessions", {"target": "dev-ssh", "open_key": "oa:1"}), 201)
    h = opened["handle"]
    expect(s.call("post", "/sessions", {"target": "dev-ssh", "open_key": "oa:1"}), 200)
    expect(s.call("post", "/sessions", {"target": "dev-ssh-misconf", "open_key": "oa:1"}), 409)
    expect(s.call("post", "/sessions", {"target": "dev-ssh-badpin"}), 502)
    expect(s.call("post", "/sessions", {"target": "closed-port"}), 503)
    expect(s.call("post", "/sessions", {"target": "no-such-target"}), 404)
    jobs = f"/sessions/{h}/jobs"
    expect(s.call("post", jobs, {"cmd": "a" * 300_000}), 413)
    done = expect(s.call("post", jobs, {"cmd": "printf hi", "login": False}), 201)
    if done.get("status") != "exited" or done.get("head") != "hi":
        raise FlowError(f"printf hi gave {short(done)}")
    job = f"{jobs}/{done['job']}"
    expect(s.call("post", job, {"yield_ms": 0}), 200)
    expect(s.call("post", job, {"offset": 99}), 400)
    expect(s.call("post", job, {"chars": "x"}), 409)
    expect(s.call("post", job, {"chars": "a" * 300_000}), 413)
    expect(s.call("post", f"{jobs}/{J0}", {}), 404)
    # A sudo_secret_ref that names no secret for the target: the config has none.
    expect(s.call("post", jobs, {"cmd": "true", "sudo": True, "sudo_secret_ref": "no-such-secret"}), 404)

    # Files, in a temporary directory the target's account (this user) owns.
    d = tempfile.mkdtemp(prefix="openapi-fs.", dir=os.environ.get("GATE_TMP") or None)
    text = f"{d}/a.txt"
    Path(text).write_bytes(b"hello\n")
    fs = f"/sessions/{h}/fs"
    got = expect(s.call("post", f"{fs}/read", {"path": text}), 200)
    if (got.get("content"), got.get("sha256")) != ("hello\n", hashlib.sha256(b"hello\n").hexdigest()):
        raise FlowError(f"fs_read of {text} gave {short(got)}")
    expect(s.call("post", f"{fs}/read", {"path": text, "offset": 7}), 400)
    expect(s.call("post", f"{fs}/read", {"path": f"{d}/missing"}), 404)
    expect(s.call("post", f"{fs}/read", {"path": d}), 409)
    locked = f"{d}/locked"
    Path(locked).write_bytes(b"x")
    os.chmod(locked, 0)
    expect(s.call("post", f"{fs}/read", {"path": locked}), 403)
    expect(s.call("post", f"{fs}/read", {"path": "/" + "a" * 300_000}), 413)
    edited = expect(s.call("post", f"{fs}/write", {"path": text, "if_match": got["sha256"],
                                                   "edit": {"old_string": "hello", "new_string": "bye"}}), 200)
    if Path(text).read_bytes() != b"bye\n" or edited.get("sha256") != hashlib.sha256(b"bye\n").hexdigest():
        raise FlowError(f"an fs_write edit gave {short(edited)}, and the file holds {Path(text).read_bytes()!r}")
    expect(s.call("post", f"{fs}/write", {"path": text, "if_match": got["sha256"], "content": "stale"}), 409)
    expect(s.call("post", f"{fs}/write", {"path": f"{d}/new.bin", "if_match": "absent", "content": "AAEC",
                                          "encoding": "base64"}), 200)
    if Path(f"{d}/new.bin").read_bytes() != b"\x00\x01\x02":
        raise FlowError(f"a base64 fs_write wrote {Path(f'{d}/new.bin').read_bytes()!r}")
    expect(s.call("post", f"{fs}/write", {"path": f"{d}/no-such-dir/x", "if_match": "absent", "content": "x"}), 404)
    readonly = f"{d}/ro"
    os.mkdir(readonly, 0o555)
    expect(s.call("post", f"{fs}/write", {"path": f"{readonly}/x", "if_match": "absent", "content": "x"}), 403)
    expect(s.call("post", f"{fs}/write", {"path": text, "if_match": edited["sha256"], "content": "a" * 5_500_000}), 413)
    os.chmod(readonly, 0o755)
    os.chmod(locked, 0o600)

    # A tty job's screen.
    tty = expect(s.call("post", jobs, {"cmd": "printf hi", "tty": True, "cols": 40, "rows": 5,
                                       "view": "screen", "login": False}), 201)
    if (tty.get("screen") or {}).get("lines", [None])[0] != "hi":
        raise FlowError(f"a tty job's screen is {short(tty)}")
    expect(s.call("post", f"{jobs}/{tty['job']}", {"view": "screen"}), 200)

    # A queued job: dev-ssh has two job slots. The two holders end by their timeout, not by a
    # signal, in case one of them queued behind a channel that was still closing.
    for _ in range(2):
        expect(s.call("post", jobs, {"cmd": "sleep 30", "login": False, "timeout_ms": 2000, "yield_ms": 0}), 201)
    queued = expect(s.call("post", jobs, {"cmd": "true", "login": False, "yield_ms": 0}), 201)
    if queued.get("status") != "queued":
        raise FlowError(f"a third job on two slots is {short(queued)}, not queued")
    expect(s.call("post", f"{jobs}/{queued['job']}", {"yield_ms": 0}), 200)
    ended = expect(s.call("post", f"{jobs}/{queued['job']}", {"yield_ms": 15000}), 200)
    if ended.get("status") != "exited":
        raise FlowError(f"the queued job didn't run: {short(ended)}")

    # A target that allows fewer sessions than max_sessions says: 503.
    m = expect(s.call("post", "/sessions", {"target": "dev-ssh-misconf"}), 201)["handle"]
    mjobs = f"/sessions/{m}/jobs"
    held = [expect(s.call("post", mjobs, {"cmd": "sleep 30", "login": False, "yield_ms": 0}), 201)["job"]
            for _ in range(3)]
    expect(s.call("post", mjobs, {"cmd": "true", "login": False, "yield_ms": 0}), 503)
    expect(s.call("post", f"{mjobs}/{held[0]}", {"signal": "KILL"}), 503)
    expect(s.call("post", f"/sessions/{m}/fs/read", {"path": text}), 503)
    expect(s.call("post", f"/sessions/{m}/fs/write", {"path": text, "if_match": edited["sha256"], "content": "x"}), 503)
    # Through a second session on the jobs' own target (a job belongs to its target):
    # a connection of its own, with sessions to spare.
    m2 = expect(s.call("post", "/sessions", {"target": "dev-ssh-misconf"}), 201)["handle"]
    for j in held:
        expect(s.call("post", f"/sessions/{m2}/jobs/{j}", {"signal": "KILL", "yield_ms": 5000}), 200)
    expect(s.call("delete", f"/sessions/{m2}"), 204)

    expect(s.call("delete", f"/sessions/{m}"), 204)
    expect(s.call("delete", f"/sessions/{m}"), 410)
    expect(s.call("post", mjobs, {"cmd": "true"}), 410)
    expect(s.call("post", f"{mjobs}/{J0}", {}), 410)

    # A desktop session on dev-vnc, x11vnc at 1024 x 768.
    expect(s.call("post", "/sessions", {"target": "dev-ssh", "image": {"width": 800, "height": 600}}), 400)
    d = expect(s.call("post", "/sessions", {"target": "dev-vnc", "image": {"width": 800, "height": 600}}), 201)["handle"]
    seen = expect(s.call("post", f"/sessions/{d}/observe", {}), 200)
    if seen.get("screen") != {"width": 1024, "height": 768} or (seen.get("image") or {}).get("width") != 800:
        raise FlowError(f"a 1024x768 desktop in an 800x600 profile: {short(seen)}")
    expect(s.call("post", f"/sessions/{d}/observe", {"region": {"x": 0, "y": 0, "width": 100, "height": 100},
                                                     "space": "screen", "draw_cursor": True}), 200)
    expect(s.call("post", f"/sessions/{d}/observe", {"region": {"x": 700, "y": 0, "width": 200, "height": 10}}), 400)
    expect(s.call("post", f"/sessions/{d}/observe", {"space": "a" * 300_000}), 413)
    acted = expect(s.call("post", f"/sessions/{d}/act", {"actions": [{"type": "move", "x": 10, "y": 10}],
                                                         "return": "screenshot"}), 200)
    if acted.get("actions") != 1 or not isinstance(acted.get("observation"), dict):
        raise FlowError(f"an act with a screenshot gave {short(acted)}")
    expect(s.call("post", f"/sessions/{d}/act", {"actions": [{"type": "wait", "ms": 0}], "return": "none"}), 200)
    expect(s.call("post", f"/sessions/{d}/act", {"actions": [{"type": "move", "x": 900, "y": 10}]}), 400)
    expect(s.call("post", f"/sessions/{d}/act", {"actions": [{"type": "key", "keys": "ctrl+nosuchkey"}]}), 400)
    expect(s.call("post", f"/sessions/{d}/act", {"actions": [{"type": "type", "text": "a" * 300_000}]}), 413)
    expect(s.call("post", f"/sessions/{h}/observe", {}), 400)
    expect(s.call("post", f"/sessions/{h}/act", {"actions": [{"type": "wait", "ms": 0}]}), 400)
    expect(s.call("post", f"/sessions/{d}/jobs", {"cmd": "true"}), 400)
    # The lease is the agent's, so a wait answers at once with the screen; a request for a person
    # pauses the session (acts are 403 paused), and a wait then times out.
    back = expect(s.call("post", f"/sessions/{d}/wait", {"timeout_ms": 0}), 200)
    if back.get("event") != "lease_returned" or not isinstance(back.get("observation"), dict):
        raise FlowError(f"a wait on a desktop the agent holds gave {short(back)}")
    expect(s.call("post", f"/sessions/{d}/wait", {"timeout_ms": 300001}), 400)
    expect(s.call("post", f"/sessions/{d}/wait", {"timeout_ms": "a" * 300_000}), 413)
    expect(s.call("post", f"/sessions/{d}/request-human", {"kind": "sms", "reason": "x"}), 400)
    expect(s.call("post", f"/sessions/{d}/request-human", {"kind": "login", "reason": "a" * 300_000}), 413)
    asked = expect(s.call("post", f"/sessions/{d}/request-human", {"kind": "login", "reason": "Sign in"}), 200)
    if asked.get("created") is not True or asked.get("lease", {}).get("state") != "paused":
        raise FlowError(f"a request for a person gave {short(asked)}")
    expect(s.call("post", f"/sessions/{d}/act", {"actions": [{"type": "wait", "ms": 0}]}), 403)
    # annotate draws whoever holds the lease: while the request pauses it.
    circle = {"type": "circle", "rect": {"x": 10, "y": 10, "width": 40, "height": 20}, "label": "Here"}
    drawn = expect(s.call("post", f"/sessions/{d}/annotate", {"marks": [circle], "ttl_ms": 1000}), 200)
    if drawn.get("ids") != [1] or drawn.get("count") != 1 or drawn.get("handle") != d:
        raise FlowError(f"an annotate gave {short(drawn)}")
    expect(s.call("post", f"/sessions/{d}/annotate", {}), 400)
    expect(s.call("post", f"/sessions/{d}/annotate", {"marks": [{"type": "point", "at": {"x": 8000, "y": 0}}]}), 400)
    expect(s.call("post", f"/sessions/{d}/annotate", {"marks": [{**circle, "label": "a" * 300_000}]}), 413)
    cleared = expect(s.call("post", f"/sessions/{d}/annotate", {"clear": True}), 200)
    if cleared.get("ids") != [] or cleared.get("count") != 0:
        raise FlowError(f"an annotate's clear gave {short(cleared)}")
    waited = expect(s.call("post", f"/sessions/{d}/wait", {"timeout_ms": 0}), 200)
    if waited.get("event") != "timeout" or waited.get("request", {}).get("state") != "pending":
        raise FlowError(f"a wait while the request is pending gave {short(waited)}")
    expect(s.call("delete", f"/sessions/{d}"), 204)
    expect(s.call("post", f"/sessions/{d}/observe", {}), 410)
    expect(s.call("post", f"/sessions/{d}/act", {"actions": [{"type": "wait", "ms": 0}]}), 410)
    expect(s.call("post", f"/sessions/{d}/wait", {}), 410)
    expect(s.call("post", f"/sessions/{d}/request-human", {"kind": "login", "reason": "Sign in"}), 410)
    expect(s.call("post", f"/sessions/{d}/annotate", {"clear": True}), 410)
    expect(s.call("delete", f"/sessions/{h}"), 204)

    # Sandbox targets. *.sbx.invalid is [sandboxes]' one domain, and registering dials nothing, so
    # nothing needs to resolve it.
    body = {"name": "sbx-flow-1", "kind": "vnc", "url": "wss://a.sbx.invalid/websockify"}
    expect(s.call("post", "/targets", body), 201)
    expect(s.call("post", "/targets", body), 200)
    expect(s.call("post", "/targets", {**body, "url": "wss://a.example.com/"}), 403)
    expect(s.call("post", "/targets", {**body, "url": "wss://" + "a" * 300_000}), 413)
    for i in range(2, 40):
        ex = s.call("post", "/targets", {**body, "name": f"sbx-flow-{i}"})
        if ex["status"] == 409:
            break
        expect(ex, 201)
    else:
        raise FlowError("registrations never reached the cap of 16 (409)")
    expect(s.call("delete", "/targets/sbx-flow-1"), 204)
    expect(s.call("delete", "/targets/sbx-flow-1"), 404)

    # openapi.sh's [embed] names the dev principal.
    expect(s.call("post", "/embed/tickets", {"target": "dev-ssh", "user": "u@openapi", "jwk": JWK}), 200)
    expect(s.call("post", "/embed/tickets", {"target": "no-such-target", "user": "u@openapi", "jwk": JWK}), 404)
    expect(s.call("post", "/embed/tickets", {"target": "dev-ssh", "user": "a" * 5_000, "jwk": JWK}), 413)
    # --dev's dev principal has no role to grant; its events stream.
    expect(s.call("post", "/embed/tickets", {"target": "dev-ssh", "user": "u@openapi", "role": "ops", "jwk": JWK}), 403)
    expect(s.call("get", "/embed/events"), 200)
    expect(s.call("get", "/embed/events?after=0&wait_ms=0"), 200)
    expect(s.call("get", "/embed/events?after=x"), 400)
    # The conventions' operations, by DPoP (the dev principal) and as --dev's browser (no
    # Authorization). openapi.sh's server has five targets, so a page of two has a next cursor.
    for who in (TOKEN, None):
        expect(s.call("get", "/me", auth=who), 200)
        page = expect(s.call("get", "/targets?limit=2", auth=who), 200)
        cursor = urllib.parse.quote(str(page["next_cursor"]), safe="")
        expect(s.call("get", f"/targets?limit=2&cursor={cursor}", auth=who), 200)
        expect(s.call("get", "/targets/dev-ssh", auth=who), 200)
    expect(s.call("get", "/targets?kind=vnc&q=dev"), 200)
    expect(s.call("get", "/targets?limit=0"), 400)
    expect(s.call("get", "/targets?limit=201"), 400)
    expect(s.call("get", "/targets?bogus=1"), 400)
    expect(s.call("get", "/targets?kind=telnet"), 400)
    expect(s.call("get", f"/targets?q=other&cursor={cursor}"), 400)
    expect(s.call("get", "/targets/no-such-target"), 404)
    # A query on an operation that takes none is 400 naming it (the conventions' filters rule).
    expect(s.call("get", "/me?bogus=1"), 400)
    expect(s.call("get", "/targets/dev-ssh?bogus=1"), 400)
    launch = expect(s.call("post", "/launches", {"target": "dev-ssh"}, auth=None), 200)
    expect(s.call("post", "/launches", {"target": "dev-ssh", "pad": "a" * 5_000}, auth=None), 413)
    expect(s.call("post", "/tickets", {"code": launch["code"], "jwk": JWK}, auth=None), 200)
    expect(s.call("post", "/tickets", {"code": launch["code"], "jwk": JWK}, auth=None), 401)
    expect(s.call("post", "/tickets", {"code": "a" * 5_000, "jwk": JWK}, auth=None), 413)
    admin_flows(s)
    prefs_flows(s)
    people_flows(s)
    passkey_flows(s)
    push_flows(s)
    chat_flows(s)
    recording_flows(s)
    live_flows(s)
    agents_flows(s)
    host_fetch_flows(s)
    target_test_flows(s)
    ssh_user_ca_flows(s)
    field_template_flows(s)
    invite_flows(s)
    admin_views_flows(s)
    mail_flows(s)
    speech_flows(s)
    node_flows(s)
    group_flows(s)
    key_flows(s)
    mine_flows(s)
    runs_flows(s)
    lease_flows(s)
    approval_flows(s)


def group_flows(s):
    """Every status of the folders' operations, as the dev principal, an admin in --dev: a folder
    made with its parent and its roles set by its tag, a target put in it and listed by its
    folder, the folders browsed, the folder moved, refused while it holds anything, and removed
    with what it holds (its target put in its parent). Nothing is dialed."""
    none_match, any_match = {"If-None-Match": "*"}, {"If-Match": "*"}
    g = "/admin/target-groups/api-g1%2Feast"
    expect(s.call("put", g, {"roles": []}), 428)
    expect(s.call("put", g, {"roles": []}, headers=any_match), 404)
    expect(s.call("put", "/admin/target-groups/Bad", {"roles": []}, headers=none_match), 400)
    expect(s.call("put", g + "?bogus=1", {"roles": []}, headers=none_match), 400)
    expect(s.call("put", g, {"roles": ["a b"]}, headers=none_match), 400)
    expect(s.call("put", g, {"pad": "a" * 20_000}, headers=none_match), 413)
    made = expect(s.call("put", g, {"roles": ["openapi"]}, headers=none_match), 201)
    if (made.get("path"), made.get("name"), made.get("parent"), made.get("roles")) != (
            "api-g1/east", "east", "api-g1", ["openapi"]):
        raise FlowError(f"admin_target_group_put answered {short(made)}")
    expect(s.call("put", g, {"roles": []}, headers=none_match), 412)
    changed = expect(s.call("put", g, {"roles": ["openapi", "other"]}, headers={"If-Match": made["etag"]}), 200)
    expect(s.call("put", g, {"roles": []}, headers={"If-Match": made["etag"]}), 412)
    top = expect(s.call("get", "/admin/target-groups"), 200)
    if "api-g1" not in [i.get("path") for i in top.get("items", [])]:
        raise FlowError(f"admin_target_group_list answered {short(top)} with api-g1 made")
    expect(s.call("get", "/admin/target-groups?parent=api-g1&limit=1"), 200)
    expect(s.call("get", "/admin/target-groups?parent=Bad"), 400)
    if expect(s.call("get", g), 200) != changed:
        raise FlowError("admin_target_group_get doesn't answer what admin_target_group_put did")
    expect(s.call("get", g + "?bogus=1"), 400)
    expect(s.call("get", "/admin/target-groups/no-such-group"), 404)
    # A target in it: listed by its folder, and by the folder above it with deep.
    t1 = {"name": "api-g1t", "kind": "ssh", "address": {"type": "tcp", "host": "192.0.2.1", "port": 22},
          "user": "u", "host_trust": {"type": "pin", "sha256": "SHA256:" + "A" * 43}, "password_ref": None,
          "max_sessions": 10, "sudo_path": "/usr/bin/sudo", "osc52": "deny", "osc8_schemes": ["http", "https"],
          "files": "both", "roles": [], "tags": []}
    t = "/admin/targets/api-g1t"
    tmade = expect(s.call("put", t, t1, headers=none_match), 201)
    if tmade.get("group") is not None:
        raise FlowError(f"a new target answered {short(tmade)}, in a folder")
    put = s.call("post", t + "/group", {"group": "api-g1/east"})
    placed = expect(put, 200)
    if placed.get("group") != "api-g1/east" or placed.get("etag") != tmade["etag"]:
        raise FlowError(f"admin_target_group_set answered {short(placed)}")
    expect(s.call("post", t + "/group", {"group": "Bad"}), 400)
    expect(s.call("post", t + "/group?bogus=1", {"group": None}), 400)
    expect(s.call("post", t + "/group", {"pad": "a" * 20_000}), 413)
    expect(s.call("post", "/admin/targets/no-such-target/group", {"group": None}), 404)
    expect(s.call("post", "/admin/targets/dev-ssh/group", {"group": "api-g1"}), 403)
    listed = expect(s.call("get", "/targets?group=api-g1%2Feast"), 200)
    if [(i["name"], i.get("group")) for i in listed["items"]] != [("api-g1t", "api-g1/east")]:
        raise FlowError(f"target_list of a folder answered {short(listed)}")
    deep = expect(s.call("get", "/targets?group=api-g1&deep=true"), 200)
    if [i["name"] for i in deep["items"]] != ["api-g1t"]:
        raise FlowError(f"target_list of a folder and those below it answered {short(deep)}")
    expect(s.call("get", "/targets?deep=true"), 400)
    expect(s.call("get", "/admin/targets?group=api-g1%2Feast"), 200)
    browsed = expect(s.call("get", "/target-groups"), 200)
    if "api-g1" not in [i.get("path") for i in browsed.get("items", [])]:
        raise FlowError(f"target_group_list answered {short(browsed)} with a target in api-g1/east")
    inner = expect(s.call("get", "/target-groups?parent=api-g1"), 200)
    if inner.get("items") != [{"path": "api-g1/east", "name": "east"}]:
        raise FlowError(f"target_group_list of api-g1 answered {short(inner)}")
    expect(s.call("get", "/target-groups?bogus=1"), 400)
    # Moved: into itself or onto a folder that is there, refused.
    mv = g + "/move"
    expect(s.call("post", mv, {"to": "api-g1/east/x"}), 400)
    expect(s.call("post", mv + "?bogus=1", {"to": "api-g2"}), 400)
    expect(s.call("post", mv, {"pad": "a" * 20_000}), 413)
    expect(s.call("post", mv, {"to": "api-g1"}), 412)
    expect(s.call("post", "/admin/target-groups/no-such-group/move", {"to": "api-g3"}), 404)
    moved = expect(s.call("post", mv, {"to": "api-g2/west"}), 200)
    if moved.get("path") != "api-g2/west" or moved.get("targets") != 1:
        raise FlowError(f"admin_target_group_move answered {short(moved)}")
    # Removed: refused while it holds anything, then with what it holds.
    w = "/admin/target-groups/api-g2"
    g2 = expect(s.call("get", w), 200)
    expect(s.call("delete", w), 428)
    expect(s.call("delete", w, headers={"If-Match": '"0"'}), 412)
    expect(s.call("delete", w + "?contents=maybe", headers=any_match), 400)
    held = s.call("delete", w, headers=any_match)
    expect(held, 409)
    if "1 target and 1 folder" not in (error_of(held).get("message") or ""):
        raise FlowError(f"a folder that holds a target answered {short(held['raw'].decode(errors='replace'))}")
    expect(s.call("delete", w + "?contents=true", headers={"If-Match": g2["etag"]}), 204)
    expect(s.call("delete", w, headers=any_match), 404)
    if expect(s.call("get", t), 200).get("group") is not None:
        raise FlowError("a top folder removed with its target left it in a folder")
    # Renamed: a name that breaks the rule, its own, or one in use refused; then
    # found by its new name alone.
    rn = t + "/rename"
    expect(s.call("post", rn, {"name": "Bad"}), 400)
    expect(s.call("post", rn, {"name": "api-g1t"}), 400)
    expect(s.call("post", rn + "?bogus=1", {"name": "api-g1u"}), 400)
    expect(s.call("post", rn, {"pad": "a" * 70_000}), 413)
    expect(s.call("post", rn, {"name": "dev-ssh"}), 412)
    expect(s.call("post", "/admin/targets/no-such-target/rename", {"name": "api-g1u"}), 404)
    expect(s.call("post", "/admin/targets/dev-ssh/rename", {"name": "api-g1u"}), 403)
    renamed = expect(s.call("post", rn, {"name": "api-g1u"}), 200)
    if renamed.get("settings", {}).get("name") != "api-g1u":
        raise FlowError(f"admin_target_rename answered {short(renamed)}")
    expect(s.call("get", t), 404)
    t = "/admin/targets/api-g1u"
    expect(s.call("delete", t, headers=any_match), 204)
    expect(s.call("delete", "/admin/target-groups/api-g1", headers=any_match), 204)


def enrol(s, key, hostname):
    """A computer's enrolment with an enrolment key, as `salsa-client enrol URL --key KEY` sends it
    (`POST /client/enrol`, at the server's root, with no credentials but the key): its target."""
    conn = http.client.HTTPSConnection(s.host, s.port, context=s.ctx, timeout=60)
    try:
        conn.request("POST", "/client/enrol", body=json.dumps({"key": key, "hostname": hostname}),
                     headers={"Content-Type": "application/json"})
        response = conn.getresponse()
        raw = response.read()
    finally:
        conn.close()
    if response.status != 200:
        raise FlowError(f"POST /client/enrol answered {response.status}: {short(raw.decode(errors='replace'))}")
    return json.loads(raw)


def key_flows(s):
    """Every status of the enrolment keys' operations and the waiting computers', as the dev
    principal. A key with admission enrols two computers, through the client's own enrolment
    request (no client runs: nothing is dialed); one is admitted into the key's folder, the other
    refused; then the key is revoked and the admitted computer removed."""
    k = "/admin/client-keys"
    body = {"folder": "api-k1/east", "offers": "desktop", "shell_user": None, "admit": True, "cap": 5,
            "per_minute": 60, "ttl_s": 3600}
    expect(s.call("post", k + "?bogus=1", body), 400)
    expect(s.call("post", k, {**body, "offers": "all"}), 400)
    expect(s.call("post", k, {**body, "shell_user": "ops"}), 400)
    expect(s.call("post", k, {**body, "offers": "shell"}), 400)
    expect(s.call("post", k, {**body, "pad": "a" * 70_000}), 413)
    made = expect(s.call("post", k, body), 201)
    key = made.get("client_key") or {}
    if not made.get("key", "").startswith("sek_") or (key.get("folder"), key.get("state"), key.get("enrolled")) != (
            "api-k1/east", "live", 0) or not made.get("url", "").startswith("https://"):
        raise FlowError(f"admin_client_key_make answered {short(made)}")
    listed = expect(s.call("get", k + "?limit=1"), 200)
    if [i.get("id") for i in listed.get("items", [])] != [key["id"]]:
        raise FlowError(f"admin_client_key_list's first page answered {short(listed)}, not the newest key")
    expect(s.call("get", k + "?bogus=1"), 400)
    a = enrol(s, made["key"], "api-k1-a")["target"]
    b = enrol(s, made["key"], "api-k1-b")["target"]
    w = "/admin/waiting-computers"
    waiting = expect(s.call("get", w), 200)
    if sorted(i.get("name") for i in waiting.get("items", [])) != sorted([a, b]):
        raise FlowError(f"admin_client_waiting_list answered {short(waiting)}")
    expect(s.call("get", w + "?bogus=1"), 400)
    seen = expect(s.call("get", f"/admin/targets/{a}"), 200)
    if (seen.get("client") or {}).get("waiting") is not True or seen.get("group") is not None:
        raise FlowError(f"a waiting computer's target answered {short(seen)}")
    t = f"/admin/targets/{a}/client"
    expect(s.call("post", t + "/admit?bogus=1"), 400)
    admitted = expect(s.call("post", t + "/admit"), 200)
    if admitted.get("group") != "api-k1/east" or (admitted.get("client") or {}).get("waiting") is not False:
        raise FlowError(f"admin_client_admit answered {short(admitted)}")
    expect(s.call("post", t + "/admit"), 404)
    expect(s.call("post", t + "/refuse"), 404)
    expect(s.call("post", f"/admin/targets/{b}/client/refuse?bogus=1"), 400)
    expect(s.call("post", f"/admin/targets/{b}/client/refuse"), 204)
    expect(s.call("get", f"/admin/targets/{b}"), 404)
    expect(s.call("post", "/admin/targets/dev-ssh/client/admit"), 404)
    r = f"{k}/{key['id']}/revoke"
    expect(s.call("post", r + "?bogus=1"), 400)
    revoked = expect(s.call("post", r), 200)
    if revoked.get("state") != "revoked" or revoked.get("revoked_at") is None or revoked.get("enrolled") != 2:
        raise FlowError(f"admin_client_key_revoke answered {short(revoked)}")
    expect(s.call("post", r), 200)
    expect(s.call("post", f"{k}/ek-000000000000/revoke"), 404)
    expect(s.call("delete", f"/admin/targets/{a}", headers={"If-Match": "*"}), 204)
    expect(s.call("delete", "/admin/target-groups/api-k1?contents=true", headers={"If-Match": "*"}), 204)
    # Off until an admin chooses, nothing halted, and no client said a build.
    u = "/admin/client-updates"
    updates = expect(s.call("get", u), 200)
    if (updates.get("mode"), updates.get("halted"), updates.get("fleet")) != ("off", None, []):
        raise FlowError(f"admin_client_updates_get answered {short(updates)}")
    expect(s.call("get", u + "?bogus=1"), 400)


def admin_flows(s):
    """Every status of the admin operations, as the dev principal, an admin in --dev. Nothing is
    dialed: the target's address is a documentation range (RFC 5737), and the secret is bound to it
    alone. dev-ssh is a target of the config file, so it is read-only."""
    none_match, any_match = {"If-None-Match": "*"}, {"If-Match": "*"}
    t1 = {"name": "api-t1", "kind": "ssh", "address": {"type": "tcp", "host": "192.0.2.1", "port": 22},
          "user": "u", "host_trust": {"type": "pin", "sha256": "SHA256:" + "A" * 43}, "password_ref": None,
          "max_sessions": 10, "sudo_path": "/usr/bin/sudo", "osc52": "deny", "osc8_schemes": ["http", "https"],
          "files": "both", "roles": [], "tags": []}
    t = "/admin/targets/api-t1"
    expect(s.call("put", t, t1), 428)
    expect(s.call("put", t, t1, headers=any_match), 404)
    made = expect(s.call("put", t, t1, headers=none_match), 201)
    expect(s.call("put", t, t1, headers=none_match), 412)
    expect(s.call("put", t, {**t1, "name": "api-t2"}, headers={"If-Match": made["etag"]}), 400)
    expect(s.call("put", "/admin/targets/Bad_Name", {**t1, "name": "Bad_Name"}, headers=none_match), 400)
    expect(s.call("put", t, {"pad": "a" * 70_000}, headers=none_match), 413)
    changed = expect(s.call("put", t, {**t1, "tags": ["openapi"]}, headers={"If-Match": made["etag"]}), 200)
    expect(s.call("put", t, t1, headers={"If-Match": made["etag"]}), 412)
    config = expect(s.call("get", "/admin/targets/dev-ssh"), 200)
    expect(s.call("put", "/admin/targets/dev-ssh", config["settings"], headers=any_match), 403)
    expect(s.call("delete", "/admin/targets/dev-ssh", headers=any_match), 403)
    expect(s.call("get", "/admin/targets?limit=2"), 200)
    expect(s.call("get", "/admin/targets?kind=ssh&q=api"), 200)
    expect(s.call("get", "/admin/targets?bogus=1"), 400)
    expect(s.call("get", t), 200)
    expect(s.call("get", t + "?bogus=1"), 400)
    expect(s.call("get", "/admin/targets/no-such-target"), 404)
    sec = "/admin/secrets/api-s1"
    w = {"value": "openapi-secret-1", "targets": ["api-t1"]}
    expect(s.call("put", sec, w), 428)
    expect(s.call("put", sec, w, headers=any_match), 404)
    smade = expect(s.call("put", sec, w, headers=none_match), 201)
    expect(s.call("put", sec, w, headers=none_match), 412)
    expect(s.call("put", sec, {**w, "value": "short"}, headers=none_match), 400)
    expect(s.call("put", sec, {**w, "value": "a" * 70_000}, headers=none_match), 413)
    expect(s.call("get", "/admin/secrets?target=api-t1"), 200)
    expect(s.call("get", "/admin/secrets?bogus=1"), 400)
    sreplaced = expect(s.call("put", sec, {**w, "value": "openapi-secret-2"}, headers={"If-Match": smade["etag"]}), 200)
    expect(s.call("put", sec, w, headers={"If-Match": smade["etag"]}), 412)
    expect(s.call("delete", sec), 428)
    expect(s.call("delete", sec, headers={"If-Match": smade["etag"]}), 412)
    expect(s.call("delete", sec + "?bogus=1", headers=any_match), 400)
    expect(s.call("delete", sec, headers={"If-Match": sreplaced["etag"]}), 204)
    expect(s.call("delete", sec, headers=any_match), 404)
    expect(s.call("delete", t + "?bogus=1", headers=any_match), 400)
    expect(s.call("delete", t), 428)
    expect(s.call("delete", t, headers={"If-Match": made["etag"]}), 412)
    expect(s.call("delete", t, headers={"If-Match": changed["etag"]}), 204)
    expect(s.call("delete", t, headers=any_match), 404)
    # A client target's code; none for a target that isn't a client's.
    c = "/admin/targets/api-c1"
    c1 = {"name": "api-c1", "kind": "vnc", "address": {"type": "client"}, "user": None, "password_ref": None,
          "cert_sha256": None, "cert_ca": None, "clipboard": {"mode": "both", "max_bytes": 1048576, "formats": "text-html-image", "max_image_bytes": 8388608}, "roles": [], "tags": []}
    cmade = expect(s.call("put", c, c1, headers=none_match), 201)
    if cmade.get("client", {}).get("hostname", "x") is not None:
        raise FlowError(f"a new client target's client is {short(cmade.get('client'))}")
    code = expect(s.call("post", c + "/client/code"), 201)
    if code.get("pin") is None or not code.get("url", "").startswith("https://"):
        raise FlowError(f"admin_target_client_code answered {short(code)}")
    expect(s.call("post", c + "/client/code?bogus=1"), 400)
    expect(s.call("post", "/admin/targets/dev-ssh/client/code"), 404)
    expect(s.call("delete", c, headers={"If-Match": cmade["etag"]}), 204)
    expect(s.call("post", c + "/client/code"), 404)


def prefs_flows(s):
    """Every status of the preferences operations, as the dev principal, whose
    preferences these are on this check's own server. They end as the defaults."""
    defaults = {"escape_chord": "Ctrl+Alt+Shift+Enter", "keyboard_layout": "auto", "cmd_as_ctrl": "auto",
                "muted": False, "screen_reader": False, "recent_targets": True,
                "notify": ["confirm", "reply", "request", "failed", "ended"], "palette_key": True,
                "input_takes_over": True}
    p = "/me/preferences"
    got = expect(s.call("get", p), 200)
    expect(s.call("get", p + "?bogus=1"), 400)
    expect(s.call("put", p, defaults), 428)
    expect(s.call("put", p, defaults, headers={"If-None-Match": "*"}), 412)
    expect(s.call("put", p, {"pad": "a" * 5_000}, headers={"If-Match": "*"}), 413)
    expect(s.call("put", p, {**defaults, "escape_chord": "Ctrl+KeyK"}, headers={"If-Match": "*"}), 400)
    changed = {**defaults, "escape_chord": "Ctrl+Alt+Shift+KeyK", "muted": True}
    expect(s.call("put", p, changed, headers={"If-Match": got["etag"]}), 200)
    expect(s.call("put", p, changed, headers={"If-Match": got["etag"]}), 412)
    expect(s.call("put", p, defaults, headers={"If-Match": "*"}), 200)
    # --dev's browser's recent targets, a query's 400s, then a list of at most `limit` targets it
    # may use.
    r = "/me/recent-targets"
    expect(s.call("get", r + "?bogus=1", auth=None), 400)
    expect(s.call("get", r + "?limit=0", auth=None), 400)
    expect(s.call("get", r + "?limit=51", auth=None), 400)
    recent = expect(s.call("get", r + "?limit=1", auth=None), 200)
    if not isinstance(recent.get("items"), list) or len(recent["items"]) > 1:
        raise FlowError(f"recent_target_list answered {short(recent)} for limit=1")
    expect(s.call("get", r, auth=None), 200)


def people_flows(s):
    """Every status of the users' and roles' operations, as the dev principal, an admin in --dev.
    --dev has no sign-in, so the flows write one user into the store, as an identity provider's
    sign-in would; its roles end as none."""
    uid = "u-0000000000000000000000f1"
    db = sqlite3.connect(s.state / "salsa.db", timeout=5)
    with db:
        db.execute("INSERT OR IGNORE INTO users (id, issuer, subject, email, email_verified, name, created_at, "
                   "last_login_at) VALUES (?, 'https://idp.invalid', 'openapi', 'openapi-user@example.test', 1, "
                   "'OpenAPI User', 0, 0)", (uid,))
    db.close()
    u = f"/admin/users/{uid}"
    got = expect(s.call("get", u), 200)
    expect(s.call("get", u + "?bogus=1"), 400)
    expect(s.call("get", f"/admin/users/{U0}"), 404)
    expect(s.call("get", "/admin/users?q=openapi&limit=1"), 200)
    expect(s.call("get", "/admin/users?bogus=1"), 400)
    body = {"roles": ["openapi"], "disabled": False}
    expect(s.call("put", u, body), 428)
    expect(s.call("put", u, body, headers={"If-None-Match": "*"}), 412)
    expect(s.call("put", f"/admin/users/{U0}", body, headers={"If-Match": "*"}), 404)
    expect(s.call("put", u, {"roles": [], "disabled": False, "pad": "a" * 5_000}, headers={"If-Match": "*"}), 413)
    expect(s.call("put", u, {"roles": ["Bad_Role"], "disabled": False}, headers={"If-Match": "*"}), 400)
    changed = expect(s.call("put", u, body, headers={"If-Match": got["etag"]}), 200)
    expect(s.call("put", u, body, headers={"If-Match": got["etag"]}), 412)
    expect(s.call("get", "/admin/roles?limit=1"), 200)
    expect(s.call("get", "/admin/roles?bogus=1"), 400)
    expect(s.call("put", u, {"roles": [], "disabled": False}, headers={"If-Match": changed["etag"]}), 200)
    # Admin roles: the user removed, by their tag.
    expect(s.call("delete", u), 428)
    expect(s.call("delete", u + "?bogus=1", headers={"If-Match": "*"}), 400)
    expect(s.call("delete", f"/admin/users/{U0}", headers={"If-Match": "*"}), 404)
    expect(s.call("delete", u, headers={"If-Match": changed["etag"]}), 412)
    # Its answer names the targets its agents' jobs couldn't be stopped on: it had none.
    removed = expect(s.call("delete", u, headers={"If-Match": "*"}), 200)
    if removed != {"unreached": []}:
        bad(f"DELETE {u} answered {removed}, want {{\"unreached\": []}}")
    expect(s.call("get", u), 404)


def passkey_flows(s):
    """What --dev's browser, which isn't a person who signs in, gets from the passkey operations: a
    query's 400, a body's 413 and 400, a missing If-Match's 428, then 403. Their answers to a person
    are login mode's (UNEXERCISED, above)."""
    pk = "/me/passkeys/pk-000000000000000000000000"
    expect(s.call("get", "/me/passkeys?bogus=1", auth=None), 400)
    expect(s.call("get", "/me/passkeys", auth=None), 403)
    expect(s.call("post", "/me/passkeys/registrations?bogus=1", auth=None), 400)
    expect(s.call("post", "/me/passkeys/registrations", auth=None), 403)
    expect(s.call("post", "/me/passkeys", {"ceremony": "a" * 70_000, "credential": {}}, auth=None), 413)
    expect(s.call("post", "/me/passkeys", {"ceremony": 1, "credential": {}}, auth=None), 400)
    expect(s.call("post", "/me/passkeys", {"ceremony": "a" * 43, "credential": {}}, auth=None), 403)
    expect(s.call("delete", pk + "?bogus=1", auth=None, headers={"If-Match": "*"}), 400)
    expect(s.call("delete", pk, auth=None), 428)
    expect(s.call("delete", pk, auth=None, headers={"If-Match": "*"}), 403)


def push_flows(s):
    """Every status of the push subscriptions' operations but 500, as --dev's browser, whose
    subscriptions these are. A subscription needs no push service to be kept: it is sent to only
    when a run of the person's notifies. It ends forgotten."""
    p = "/me/push-subscriptions"
    expect(s.call("get", p + "?bogus=1", auth=None), 400)
    listed = expect(s.call("get", p + "?limit=1", auth=None), 200)
    key = listed["application_server_key"]
    sub = {"endpoint": "https://push.example.test/openapi/1", "keys": {"p256dh": key, "auth": "AAAAAAAAAAAAAAAAAAAAAA"}}
    expect(s.call("post", p + "?bogus=1", sub, auth=None), 400)
    expect(s.call("post", p, {**sub, "endpoint": "https://push.example.test/" + "a" * 5_000}, auth=None), 413)
    expect(s.call("post", p, {**sub, "endpoint": "http://push.example.test/openapi"}, auth=None), 400)
    expect(s.call("post", p, {**sub, "keys": {"p256dh": "AAAA", "auth": "AAAA"}}, auth=None), 400)
    made = expect(s.call("post", p, sub, auth=None), 201)
    again = expect(s.call("post", p, sub, auth=None), 200)
    one = f"{p}/{made['id']}"
    expect(s.call("delete", one + "?bogus=1", auth=None, headers={"If-Match": "*"}), 400)
    expect(s.call("delete", one, auth=None), 428)
    expect(s.call("delete", one, auth=None, headers={"If-Match": '"' + "0" * 32 + '"'}), 412)
    expect(s.call("delete", one, auth=None, headers={"If-Match": again["etag"]}), 204)
    expect(s.call("delete", one, auth=None, headers={"If-Match": "*"}), 404)


def chat_flows(s):
    """The statuses of a person's Teams, Slack and Discord links that a --dev server with no
    bots reaches, as its browser: the link read (no bot, nothing linked), a code refused for want
    of a bot, and a delete of no link; and a chat there is no such thing as (404)."""
    for chat in ("teams", "slack", "discord"):
        p = f"/me/chats/{chat}"
        expect(s.call("get", p + "?bogus=1", auth=None), 400)
        shown = expect(s.call("get", p, auth=None), 200)
        want = {"chat": chat, "bot": False, "linked": None, "code": None, "command": None, "etag": shown.get("etag")}
        if shown != want:
            bad(f"chat_link_get {chat} with no bot answered {short(shown)}")
        expect(s.call("post", p + "/code?bogus=1", auth=None), 400)
        expect(s.call("post", p + "/code", auth=None), 404)
        expect(s.call("delete", p + "?bogus=1", auth=None, headers={"If-Match": "*"}), 400)
        expect(s.call("delete", p, auth=None), 428)
        expect(s.call("delete", p, auth=None, headers={"If-Match": "*"}), 404)
    expect(s.call("get", "/me/chats/irc", auth=None), 404)


def flip_seal(path):
    """Flips one bit of a recording's segment 0 seal (as gate 41's records.sh does: past the header, the
    segment's length, its fixed fields and two bytes of the seal); a second call puts it back."""
    b = bytearray(path.read_bytes())
    first = 14 + int.from_bytes(b[10:14], "big")
    b[first + 4 + 61 + 2] ^= 0x01
    path.write_bytes(bytes(b))


def recording_ended(s, rid):
    """Waits for the recording `rid`'s end: a session's DELETE can answer before its last segment is
    in the spool's file, and flip_seal, which writes the whole file back, would tear that segment."""
    until = time.monotonic() + 10
    while True:
        db = sqlite3.connect(s.state / "salsa.db", timeout=5)
        row = db.execute("SELECT ended FROM recordings WHERE id = ?", (rid,)).fetchone()
        db.close()
        if row and row[0]:
            return
        if time.monotonic() > until:
            raise FlowError(f"recording {rid} hasn't ended 10 s after its session's DELETE")
        time.sleep(0.02)


def recording_flows(s):
    """Every status of the recordings' operations but recording_lines' 200 (UNEXERCISED), as the dev
    principal, which reads every recording in --dev, and of embed_playback, with its grant's reads.
    An agent session of its own on dev-ssh makes an agent's recording, found by its session.opened
    entry in salsa.db's audit log (its detail names the handle); a seal bit of it is flipped to reach
    cast's and records' 409, then flipped back."""
    opened = expect(s.call("post", "/sessions", {"target": "dev-ssh", "open_key": "rec57:1"}), 201)
    h = opened["handle"]
    expect(s.call("post", f"/sessions/{h}/jobs", {"cmd": "printf REC57", "login": False}), 201)
    expect(s.call("delete", f"/sessions/{h}"), 204)
    rid = recording_of(s, h)
    recording_ended(s, rid)
    r = f"/recordings/{rid}"
    expect(s.call("get", "/recordings?kind=agent&limit=1"), 200)
    expect(s.call("get", "/recordings?kind=nope"), 400)
    expect(s.call("get", r), 200)
    expect(s.call("get", r + "?bogus=1"), 400)
    expect(s.call("get", f"/recordings/{S0}"), 404)
    expect(s.call("get", r + "/cast"), 200)
    expect(s.call("get", r + "/cast?bogus=1"), 400)
    expect(s.call("get", f"/recordings/{S0}/cast"), 404)
    expect(s.call("get", r + "/records?from_ms=0"), 200)
    expect(s.call("get", r + "/records?from_ms=-1"), 400)
    expect(s.call("get", f"/recordings/{S0}/records"), 404)
    expect(s.call("get", r + "/lines?first=0&count=1"), 409)
    expect(s.call("get", r + "/lines?first=0&count=0"), 400)
    expect(s.call("get", f"/recordings/{S0}/lines?first=0&count=1"), 404)
    recording_elsewhere_flows(s, rid)
    spool = s.state / "spool" / f"{rid}.rec"
    flip_seal(spool)
    try:
        expect(s.call("get", r + "/cast"), 409)
        expect(s.call("get", r + "/records"), 409)
    finally:
        flip_seal(spool)
    expect(s.call("get", r), 200)
    # openapi.sh's [embed] names the dev principal, which reads every recording (so an unknown
    # id is 404). Its playback grant for the recording reads it, by the scheme `playback`, and
    # nothing else: another recording is 403, another operation 401.
    granted = expect(s.call("post", "/embed/playback", {"recording": rid}), 200)
    expect(s.call("post", "/embed/playback", {}), 400)
    expect(s.call("post", "/embed/playback", {"recording": S0}), 404)
    expect(s.call("post", "/embed/playback", {"recording": "a" * 2_000}), 413)
    grant = "Playback " + granted["grant"]
    expect(s.call("get", r + "/cast", auth=grant), 200)
    expect(s.call("get", r + "/records?from_ms=0", auth=grant), 200)
    expect(s.call("get", f"/recordings/{S0}/records", auth=grant), 403)
    expect(s.call("get", r, auth=grant), 401)
    video_flows(s, rid)


def recording_elsewhere_flows(s, rid):
    """A recording another node's spool holds is 503 target_unavailable, naming that node, on
    each of a recording's operations. The index in salsa.db gains a copy of `rid`'s row under an
    id this node's spool has no file of, as another node's (a cluster's node writes its own rows
    to the store they share)."""
    other = "s-" + "e" * 24
    db = sqlite3.connect(s.state / "salsa.db", timeout=5)
    with db:
        added = db.execute(
            "INSERT INTO recordings (id, node, kind, target, principal, owner, actor, embed_user,"
            " started_at, ended, complete, duration_ms, bytes)"
            " SELECT ?, 'n-elsewhere', kind, target, principal, owner, actor, embed_user,"
            " started_at, 1, 1, duration_ms, bytes FROM recordings WHERE id = ?", (other, rid)).rowcount
    db.close()
    if added != 1:
        raise FlowError(f"no row of recording {rid} in salsa.db's recordings")
    o = f"/recordings/{other}"
    for path in (o, o + "/cast", o + "/records", o + "/lines?first=0&count=1", o + "/video",
                 o + "/checkpoint?at_ms=0", o + "/trajectory", o + "/image?sha256=" + "0" * 64):
        ex = s.call("get", path)
        expect(ex, 503)
        error = error_of(ex)
        if error.get("code") != "target_unavailable" or "n-elsewhere" not in (error.get("message") or ""):
            raise FlowError(f"{where(ex)}: want target_unavailable naming node n-elsewhere; got {error}")


def recording_of(s, h):
    """The recording of the agent session `h`: the subject of the session.opened entry in salsa.db's
    audit log whose detail names the handle."""
    rid = None
    db = sqlite3.connect(s.state / "salsa.db", timeout=5)
    for (entry,) in db.execute("SELECT entry FROM audit WHERE json_extract(entry, '$.action') = 'session.opened'"):
        e = json.loads(entry)
        if (e.get("detail") or {}).get("handle") == h:
            rid = e.get("subject")
    db.close()
    if not isinstance(rid, str) or not rid.startswith("s-"):
        raise FlowError(f"no session.opened entry names handle {h}")
    return rid


def video_flows(s, terminal):
    """Item 73: every status of recording_video, as the dev principal, which reads every recording in
    --dev. An agent desktop of its own on dev-vnc makes a desktop recording; a seal bit of it flipped
    is 409 (the video is made only from a recording that verifies, so before it is made), then it is
    whole (200, an MP4) and a range of it (206); a range past its end, a parameter it doesn't take
    and the terminal recording `terminal` (no video) are 400, and an unknown id 404."""
    d = expect(s.call("post", "/sessions", {"target": "dev-vnc", "open_key": "video73:1"}), 201)["handle"]
    expect(s.call("post", f"/sessions/{d}/observe", {}), 200)
    expect(s.call("delete", f"/sessions/{d}"), 204)
    rid = recording_of(s, d)
    recording_ended(s, rid)
    v = f"/recordings/{rid}/video"
    spool = s.state / "spool" / f"{v.split('/')[2]}.rec"
    flip_seal(spool)
    try:
        expect(s.call("get", v), 409)
    finally:
        flip_seal(spool)
    whole = s.call("get", v)
    expect(whole, 200)
    if whole["raw"][4:8] != b"ftyp":
        raise FlowError(f"a desktop recording's video starts {whole['raw'][:12]!r}: not an MP4")
    part = s.call("get", v, headers={"Range": "bytes=0-99"})
    expect(part, 206)
    if part["raw"] != whole["raw"][:100]:
        raise FlowError(f"bytes=0-99 of the video gave {len(part['raw'])} bytes, not its first 100")
    expect(s.call("get", v, headers={"Range": f"bytes={len(whole['raw']) + 10}-"}), 400)
    expect(s.call("get", v + "?bogus=1"), 400)
    expect(s.call("get", f"/recordings/{terminal}/video"), 400)
    expect(s.call("get", f"/recordings/{S0}/video"), 404)
    # The same desktop recording's checkpoint (409 while a seal bit is flipped, then 200), a
    # missing at_ms 400, an unknown id 404: four calls.
    c = v.replace("/video", "/checkpoint")
    flip_seal(spool)
    try:
        expect(s.call("get", c + "?at_ms=0"), 409)
    finally:
        flip_seal(spool)
    shot = s.call("get", c + "?at_ms=9007199254740991")
    expect(shot, 200)
    if len(shot["raw"]) < 4 + 2 + 13 or not shot["raw"].endswith(b"\0" * 13):
        raise FlowError(f"a checkpoint's body of {len(shot['raw'])} bytes doesn't end with its end marker")
    expect(s.call("get", c), 400)
    expect(s.call("get", f"/recordings/{S0}/checkpoint?at_ms=0"), 404)
    # Its trajectory (409 while a seal bit is flipped, then 200, the lines of the CLI's export: the
    # observe's reply carried the screen) and that image (200; one it hasn't, 404), a parameter it
    # doesn't take 400: six calls.
    t = v.replace("/video", "/trajectory")
    i = v.replace("/video", "/image")
    flip_seal(spool)
    try:
        expect(s.call("get", t), 409)
        expect(s.call("get", i + "?sha256=" + "0" * 64), 409)
    finally:
        flip_seal(spool)
    got = s.call("get", t)
    expect(got, 200)
    lines = got["raw"].decode().splitlines()
    shas = [sha for line in lines for sha in (json.loads(line).get("call") or {}).get("images", [])]
    if not lines or "trajectory" not in json.loads(lines[0]) or not shas:
        raise FlowError(f"the trajectory of a desktop session that observed names no image: {lines[:3]}")
    image = s.call("get", f"{i}?sha256={shas[0]}")
    expect(image, 200)
    if not image["raw"].startswith((b"\x89PNG", b"\xff\xd8\xff")):
        raise FlowError("an observation's image is neither a PNG nor a JPEG")
    expect(s.call("get", i + "?sha256=" + "0" * 64), 404)
    expect(s.call("get", t + "?bogus=1"), 400)


def live_flows(s):
    """Every status of the live sessions' and the audit log's operations, as the dev principal, an
    admin in --dev. An agent session of its own on dev-ssh is listed, found by its session.opened
    entry (its detail names the handle), and ended; its session.ended entry is found in the audit
    log by its subject, and in the export."""
    opened = expect(s.call("post", "/sessions", {"target": "dev-ssh", "open_key": "live58:1"}), 201)
    h = opened["handle"]
    found = expect(s.call("get", f"/audit?action=session.opened&limit=200"), 200)
    rid = next((e["subject"] for e in found["items"] if (e.get("detail") or {}).get("handle") == h), None)
    if not isinstance(rid, str) or not rid.startswith("s-"):
        raise FlowError(f"no session.opened entry names handle {h}")
    listed = expect(s.call("get", "/live-sessions?limit=200"), 200)
    if not any(i["id"] == rid and i["handle"] == h for i in listed["items"]):
        raise FlowError(f"live_session_list doesn't list {rid} ({h})")
    expect(s.call("get", "/live-sessions?bogus=1"), 400)
    expect(s.call("get", "/live-sessions?limit=0"), 400)
    expect(s.call("post", f"/admin/live-sessions/{S0}/end"), 404)
    expect(s.call("post", f"/admin/live-sessions/{rid}/end?bogus=1"), 400)
    expect(s.call("post", f"/admin/live-sessions/{rid}/end"), 204)
    expect(s.call("post", f"/admin/live-sessions/{rid}/end"), 404)
    ended = expect(s.call("get", f"/audit?subject={rid}&action=session.ended"), 200)
    if len(ended["items"]) != 1:
        raise FlowError(f"audit_list finds {len(ended['items'])} session.ended entries for {rid}, not one")
    expect(s.call("get", "/audit?since=yesterday"), 400)
    expect(s.call("get", "/audit?since=2026-01-02T00:00:00Z&until=2026-01-01T00:00:00Z"), 400)
    ex = s.call("get", f"/audit/export?subject={rid}")
    expect(ex, 200)
    lines = ex["raw"].decode().splitlines()
    if not any(json.loads(line).get("action") == "session.ended" for line in lines):
        raise FlowError(f"audit_export's lines for {rid} hold no session.ended: {short(ex['raw'].decode())}")
    expect(s.call("get", "/audit/export?limit=1"), 400)
    thumbnail_flows(s)
    files_flows(s)
    share_flows(s)


def thumbnail_flows(s):
    """Every status of live_session_thumbnail, as the dev principal. An agent desktop of its own
    on dev-vnc answers a JPEG with its age; its shell session on dev-ssh has no screen (404), and
    neither has an unknown id."""
    d = expect(s.call("post", "/sessions", {"target": "dev-vnc", "open_key": "thumb:1"}), 201)["handle"]
    expect(s.call("post", f"/sessions/{d}/observe", {}), 200)
    sh = expect(s.call("post", "/sessions", {"target": "dev-ssh", "open_key": "thumb:2"}), 201)["handle"]
    listed = expect(s.call("get", "/live-sessions?limit=200"), 200)
    ids = {i["handle"]: i["id"] for i in listed["items"] if i["handle"] in (d, sh)}
    if set(ids) != {d, sh}:
        raise FlowError(f"live_session_list doesn't list both {d} and {sh}: {sorted(ids)}")
    th = s.call("get", f"/live-sessions/{ids[d]}/thumbnail")
    expect(th, 200)
    if not th["type"].startswith("image/jpeg") or not th["raw"].startswith(b"\xff\xd8"):
        raise FlowError(f"a desktop's thumbnail is {th['type']!r}, {th['raw'][:4]!r}: not a JPEG")
    if th["age"] is None or not th["age"].isdigit():
        raise FlowError(f"a thumbnail's Salsa-Age-Ms is {th['age']!r}, not whole milliseconds")
    expect(s.call("get", f"/live-sessions/{ids[sh]}/thumbnail"), 404)
    expect(s.call("get", f"/live-sessions/{S0}/thumbnail"), 404)
    expect(s.call("get", f"/live-sessions/{ids[d]}/thumbnail?bogus=1"), 400)
    expect(s.call("delete", f"/sessions/{d}"), 204)
    expect(s.call("delete", f"/sessions/{sh}"), 204)


def files_flows(s):
    """The statuses of session_file_download and session_file_upload that need no terminal session,
    as --dev's browser: a query without its path (400), a DPoP call (401, the session scheme alone),
    a foreign Origin (403) and an id no session of its has (404). A person's terminal session needs a
    browser's SWP: the rest are the router tests' (files_api_tests) and the e2e suite's
    (app-files.spec.ts). An unknown file grant (401), and embed_files' statuses that need no embed
    session."""
    f = f"/live-sessions/{S0}/file"
    for method in ("get", "post"):
        body = "" if method == "post" else None
        expect(s.call(method, f, body, auth=None), 400)
        expect(s.call(method, f + "?path=a&bogus=1", body, auth=None), 400)
        expect(s.call(method, f + "?path=a", body), 401)
        expect(s.call(method, f + "?path=a", body, auth=None, origin="https://evil.example"), 403)
        expect(s.call(method, f + "?path=a", body, auth=None), 404)
        # A file grant that is unknown is 401.
        expect(s.call(method, f + "?path=a", body, auth="Files " + "A" * 43), 401)
    # The operations on its files, folders and transfers, alike: a parameter they don't name, or one
    # that isn't what it must be, before the session is looked for.
    for method, template in TRANSFERS:
        op = OPERATIONS[(method, template)][0]
        f = (template.replace("{id}", S0).replace("{transfer}", "t-" + "0" * 24).replace("{file}", "0")
             .replace("{offer}", "drive-1"))
        body = {"session_folder_create": {"path": "a"},
                "session_transfer_create": {"direction": "download", "way": "folder", "paths": ["a"]},
                "session_transfer_part": ""}.get(op)
        q = "?offset=0" if op == "session_transfer_part" else ""
        expect(s.call(method, f + "?bogus=1", body, auth=None), 400)
        expect(s.call(method, f + q, body), 401)
        expect(s.call(method, f + q, body, auth=None, origin="https://evil.example"), 403)
        expect(s.call(method, f + q, body, auth=None), 404)
        expect(s.call(method, f + q, body, auth="Files " + "A" * 43), 401)
    # openapi.sh's [embed] names the dev principal. A file grant is for an embed terminal
    # session, which needs a browser's SWP (its 200 is the router tests' and
    # embed-files.spec.ts's): no session has S0 (404).
    expect(s.call("post", "/embed/files", {}), 400)
    expect(s.call("post", "/embed/files", {"session": S0, "user": "openapi"}), 404)
    expect(s.call("post", "/embed/files", {"session": "a" * 2_000, "user": "u"}), 413)


def share_flows(s):
    """The statuses of live_session_share that need no person's session, as --dev's browser: a
    query (400), a DPoP call (401, the session scheme alone), a foreign Origin (403) and an id no
    session of its has (404), an agent's session's included. And live_session_ask_get's and
    live_session_ask's, alike."""
    f = f"/live-sessions/{S0}/share"
    expect(s.call("post", f + "?bogus=1", None, auth=None), 400)
    expect(s.call("post", f), 401)
    expect(s.call("post", f, None, auth=None, origin="https://evil.example"), 403)
    expect(s.call("post", f, None, auth=None), 404)
    # An Ask, as a share.
    f = f"/live-sessions/{S0}/ask"
    expect(s.call("get", f + "?bogus=1", None, auth=None), 400)
    expect(s.call("get", f), 401)
    expect(s.call("get", f, None, auth=None, origin="https://evil.example"), 403)
    expect(s.call("get", f, None, auth=None), 404)
    expect(s.call("post", f + "?bogus=1", {"question": "Where?"}, auth=None), 400)
    expect(s.call("post", f, {"question": "Where?"}), 401)
    expect(s.call("post", f, {"question": "Where?"}, auth=None, origin="https://evil.example"), 403)
    expect(s.call("post", f, {"question": "Where?"}, auth=None), 404)


def agents_flows(s):
    """Every status of agents' access's admin operations, as the dev principal, an admin in --dev. A
    service principal is made with JWK (a point on the curve no one holds the key of), killed,
    lifted, its roles changed and removed; the policy is set to the built-in's text again, so
    decisions don't change. Nothing kills `dev`, which makes the calls."""
    none_match, any_match = {"If-None-Match": "*"}, {"If-Match": "*"}
    p = "/admin/principals/api-bot"
    body = {"jwk": JWK, "roles": ["openapi"]}
    expect(s.call("put", p, body), 428)
    expect(s.call("put", p, body, headers=any_match), 404)
    made = expect(s.call("put", p, body, headers=none_match), 201)
    expect(s.call("put", p, body, headers=none_match), 412)
    expect(s.call("put", "/admin/principals/Bad_Bot", body, headers=none_match), 400)
    expect(s.call("put", p, {"pad": "a" * 5_000}, headers=none_match), 413)
    expect(s.call("get", p), 200)
    expect(s.call("get", p + "?bogus=1"), 400)
    expect(s.call("get", "/admin/principals/no-such-bot"), 404)
    needs = expect(s.call("get", p + "/needs?target=no-such-target"), 200)
    if needs["met"] or "target" not in [n["what"] for n in needs["needs"]]:
        raise FlowError(f"admin_principal_needs answered {short(needs)} for a target that isn't there")
    expect(s.call("get", p + "/needs"), 400)
    expect(s.call("get", "/admin/principals/no-such-bot/needs?target=no-such-target"), 404)
    expect(s.call("get", "/admin/principals?limit=1"), 200)
    expect(s.call("get", "/admin/principals?bogus=1"), 400)
    agent = urllib.parse.quote(made["id"], safe="")
    killed = expect(s.call("post", f"/admin/agents/{agent}/kill", {"reason": "openapi"}), 200)
    if killed.get("agent") != made["id"] or killed.get("kind") != "service":
        raise FlowError(f"admin_agent_kill answered {short(killed)} for {made['id']}")
    expect(s.call("post", f"/admin/agents/{agent}/kill", {"reason": "a" * 5_000}), 413)
    expect(s.call("post", f"/admin/agents/{agent}/kill", {"reason": 7}), 400)
    expect(s.call("post", "/admin/agents/sp-000000000000000000000000/kill"), 404)
    expect(s.call("get", "/admin/kills?limit=1"), 200)
    expect(s.call("get", "/admin/kills?bogus=1"), 400)
    expect(s.call("post", f"/admin/agents/{agent}/lift?bogus=1"), 400)
    expect(s.call("post", f"/admin/agents/{agent}/lift"), 204)
    expect(s.call("post", "/admin/agents/sp-000000000000000000000000/lift"), 404)
    changed = expect(s.call("put", p, {**body, "roles": []}, headers={"If-Match": made["etag"]}), 200)
    expect(s.call("put", p, body, headers={"If-Match": made["etag"]}), 412)
    expect(s.call("delete", p), 428)
    expect(s.call("delete", p, headers={"If-Match": made["etag"]}), 412)
    expect(s.call("delete", p + "?bogus=1", headers=any_match), 400)
    expect(s.call("delete", p, headers={"If-Match": changed["etag"]}), 204)
    expect(s.call("delete", p, headers=any_match), 404)
    pol = "/admin/policy"
    got = expect(s.call("get", pol), 200)
    expect(s.call("get", pol + "?bogus=1"), 400)
    same = {"text": got["text"]}
    expect(s.call("post", pol + "/check", same), 200)
    expect(s.call("post", pol + "/check", {"text": "forbid"}), 200)
    expect(s.call("post", pol + "/check", {"txt": ""}), 400)
    expect(s.call("post", pol + "/check", {"text": "a" * 400_000}), 413)
    expect(s.call("put", pol, same), 428)
    expect(s.call("put", pol, same, headers=none_match), 412)
    expect(s.call("put", pol, {"text": "forbid"}, headers=any_match), 400)
    expect(s.call("put", pol, {"text": "a" * 400_000}, headers=any_match), 413)
    expect(s.call("put", pol, same, headers={"If-Match": got["etag"]}), 200)
    expect(s.call("put", pol, same, headers={"If-Match": got["etag"]}), 412)


def host_fetch_flows(s):
    """Every status of admin_host_fetch, as the dev principal, an admin in --dev: dev-ssh's host
    key (the test sshd's), a cloud metadata address (the destination policy's refusal),
    closed-port's address (nothing answers), a body that isn't a HostFetchRequest and one over the
    limit."""
    f = "/admin/host-fetch"
    dev = expect(s.call("get", "/admin/targets/dev-ssh"), 200)["settings"]
    at = dev["address"]
    got = expect(s.call("post", f, {"kind": "ssh", "host": at["host"], "port": at["port"]}), 200)
    if got.get("ssh", {}).get("fingerprint") != dev["host_trust"].get("sha256"):
        raise FlowError(f"admin_host_fetch answered {short(got)}, not dev-ssh's pin")
    expect(s.call("post", f, {"kind": "ssh", "host": "169.254.169.254", "port": 22}), 403)
    closed = expect(s.call("get", "/admin/targets/closed-port"), 200)["settings"]["address"]
    expect(s.call("post", f, {"kind": "ssh", "host": closed["host"], "port": closed["port"]}), 503)
    expect(s.call("post", f, {"kind": "vnc", "host": at["host"], "port": at["port"]}), 400)
    expect(s.call("post", f + "?bogus=1", {"kind": "ssh", "host": at["host"], "port": at["port"]}), 400)
    expect(s.call("post", f, {"pad": "a" * 70_000}), 413)


def target_test_flows(s):
    """Test connection: every status of admin_target_test that --dev answers, as the dev principal,
    an admin there: dev-ssh (the test sshd: reached, its pin, its certificate taken), closed-port
    (nothing answers: reach failed), a target of no such name, and a query."""
    f = "/admin/targets/%s/test"
    got = expect(s.call("post", f % "dev-ssh"), 200)
    want = {"ok": True, "reach": "passed", "trust": "passed", "sign_in": "passed", "code": None}
    if {k: got.get(k) for k in want} != want:
        raise FlowError(f"admin_target_test answered {short(got)} for dev-ssh, not {want}")
    got = expect(s.call("post", f % "closed-port"), 200)
    want = {"ok": False, "reach": "failed", "trust": "untried", "sign_in": "untried",
            "code": "target_unreachable"}
    if {k: got.get(k) for k in want} != want:
        raise FlowError(f"admin_target_test answered {short(got)} for closed-port, not {want}")
    expect(s.call("post", f % "no-such-target"), 404)
    expect(s.call("post", (f % "dev-ssh") + "?bogus=1"), 400)


def ssh_user_ca_flows(s):
    """Every status of admin_ssh_user_ca_get that --dev answers, as the dev
    principal, an admin there: the CA's line and fingerprint, and a query."""
    got = expect(s.call("get", "/admin/ssh-user-ca"), 200)
    if not got.get("public_key", "").endswith(" salsa-user-ca") or not got.get("fingerprint", "").startswith("SHA256:"):
        raise FlowError(f"admin_ssh_user_ca_get answered {short(got)}")
    expect(s.call("get", "/admin/ssh-user-ca?bogus=1"), 400)


def field_template_flows(s):
    """Every status of the field templates' operations that these flows reach, as the dev
    principal, an admin there: dev-vnc's templates (none), an approval that isn't there, a
    target of no such name, bad names, queries and a body over the limit. A template is made
    from a confirmed type_secret, which no flow here holds (UNEXERCISED)."""
    t = "/admin/targets/dev-vnc/templates"
    listed = expect(s.call("get", t), 200)
    if listed != {"items": []}:
        raise FlowError(f"admin_field_template_list answered {short(listed)} for dev-vnc, not none")
    expect(s.call("get", t + "?bogus=1"), 400)
    expect(s.call("get", "/admin/targets/no-such-target/templates"), 404)
    one, gone = t + "/login-otp", {"approval": "ap-000000000000000000000000"}
    none_match, any_match = {"If-None-Match": "*"}, {"If-Match": "*"}
    expect(s.call("put", one, gone), 428)
    expect(s.call("put", one, gone, headers=none_match), 400)
    expect(s.call("put", one, {"approval": "login-otp"}, headers=none_match), 400)
    expect(s.call("put", one, {**gone, "field": {}}, headers=none_match), 400)
    expect(s.call("put", one + "?bogus=1", gone, headers=none_match), 400)
    expect(s.call("put", t + "/Bad_Name", gone, headers=none_match), 400)
    expect(s.call("put", "/admin/targets/no-such-target/templates/login-otp", gone, headers=none_match), 404)
    expect(s.call("put", one, {"pad": "a" * 70_000}, headers=none_match), 413)
    expect(s.call("delete", one + "?bogus=1", headers=any_match), 400)
    expect(s.call("delete", one), 428)
    expect(s.call("delete", one, headers=any_match), 404)


def invite_flows(s):
    """Every status of the invitations' and the email grant's operations that --dev can answer, as the
    dev principal, an admin there. --dev makes no invitation (403), so the flows write one into the
    store, as login mode's admin_invitation_create would, and withdraw it."""
    db = sqlite3.connect(s.state / "salsa.db", timeout=5)
    with db:
        db.execute("INSERT OR IGNORE INTO invitations (id, code_sha256, email, name, roles, created_by, created_at, "
                   "expires_at) VALUES ('i-0000000000000000000000f1', randomblob(32), 'openapi-invited@example.test', "
                   "'OpenAPI Invited', '', 'dev', 0, 4102444800)")
    db.close()
    f = "/admin/invitations"
    listed = expect(s.call("get", f), 200)
    found = [i for i in listed["items"] if i["id"] == "i-0000000000000000000000f1"]
    if len(found) != 1:
        raise FlowError(f"admin_invitation_list answered {short(listed)}, without the invitation written")
    expect(s.call("get", f + "?bogus=1"), 400)
    body = {"email": "openapi-new@example.test", "name": "OpenAPI", "roles": []}
    expect(s.call("post", f, {}), 400)
    expect(s.call("post", f + "?bogus=1", body), 400)
    expect(s.call("post", f, {**body, "pad": "a" * 5_000}), 413)
    expect(s.call("post", f, body), 403)
    one = f + "/i-0000000000000000000000f1"
    expect(s.call("delete", one), 428)
    expect(s.call("delete", one, headers={"If-Match": '"0123"'}), 412)
    expect(s.call("delete", one + "?bogus=1", headers={"If-Match": found[0]["etag"]}), 400)
    expect(s.call("delete", f + "/i-000000000000000000000000", headers={"If-Match": "*"}), 404)
    expect(s.call("delete", one, headers={"If-Match": found[0]["etag"]}), 204)
    g = "/admin/grants"
    expect(s.call("post", g, {"email": "nope", "roles": []}), 400)
    expect(s.call("post", g, {"email": "openapi-granted@example.test", "roles": ["openapi-grant"], "pad": "a" * 5_000}), 413)
    got = expect(s.call("post", g, {"email": "openapi-granted@example.test", "roles": ["openapi-grant"]}), 200)
    if got != {"email": "openapi-granted@example.test", "roles": ["openapi-grant"]}:
        raise FlowError(f"admin_email_grant answered {short(got)}")


def admin_views_flows(s):
    """Every status of the hosted clients', every person's connector tokens' and the settings' admin
    operations, as the dev principal, an admin in --dev. A client is pre-registered, replaced and
    removed (the store's, though --dev has no authorization server); --dev has no connector tokens,
    so a revoke finds none."""
    none_match, any_match = {"If-None-Match": "*"}, {"If-Match": "*"}
    c = "/admin/clients/api-app"
    body = {"name": "API app", "redirect_uris": ["https://api-app.example/cb"]}
    expect(s.call("get", "/admin/clients?limit=1"), 200)
    expect(s.call("get", "/admin/clients?bogus=1"), 400)
    expect(s.call("put", c, body), 428)
    expect(s.call("put", c, body, headers=any_match), 404)
    made = expect(s.call("put", c, body, headers=none_match), 201)
    if made.get("client_id") != "api-app" or made.get("kind") != "registered" or made.get("grants") != []:
        raise FlowError(f"admin_client_put answered {short(made)}")
    expect(s.call("put", c, body, headers=none_match), 412)
    expect(s.call("put", "/admin/clients/Bad_App", body, headers=none_match), 400)
    expect(s.call("put", c, {"name": "", "redirect_uris": []}, headers=none_match), 400)
    expect(s.call("put", c, {"pad": "a" * 9_000}, headers=none_match), 413)
    changed = expect(s.call("put", c, {**body, "name": "API app two"}, headers={"If-Match": made["etag"]}), 200)
    expect(s.call("put", c, body, headers={"If-Match": made["etag"]}), 412)
    expect(s.call("delete", c), 428)
    expect(s.call("delete", c, headers={"If-Match": made["etag"]}), 412)
    expect(s.call("delete", c + "?bogus=1", headers=any_match), 400)
    expect(s.call("delete", c, headers={"If-Match": changed["etag"]}), 204)
    expect(s.call("delete", c, headers=any_match), 404)
    ct = "/admin/connector-tokens/ct-000000000000000000000000"
    expect(s.call("get", "/admin/connector-tokens?limit=1"), 200)
    expect(s.call("get", "/admin/connector-tokens?bogus=1"), 400)
    expect(s.call("delete", ct), 428)
    expect(s.call("delete", ct + "?bogus=1", headers=any_match), 400)
    expect(s.call("delete", ct, headers=any_match), 404)
    settings = expect(s.call("get", "/admin/settings"), 200)
    if settings.get("mode") != "dev":
        raise FlowError(f"admin_settings_get answered {short(settings)} in --dev")
    expect(s.call("get", "/admin/settings?bogus=1"), 400)


def mail_flows(s):
    """Every status of the mail server's admin operations, as the dev principal, an admin in
    --dev with no [smtp]: set, changed by its tag, its password's rule, removed; and a test
    mail, which --dev's principal has no email for."""
    none_match, any_match = {"If-None-Match": "*"}, {"If-Match": "*"}
    m = "/admin/mail"
    body = {"host": "127.0.0.1", "port": 9, "security": "starttls", "from": "salsa@example.test"}
    signed = {**body, "user": "salsa", "password": "openapi-mail-password"}
    got = expect(s.call("get", m), 200)
    if got != {"in_use": "none", "config": None, "app": None, "etag": None}:
        raise FlowError(f"admin_mail_get answered {short(got)} with no mail server")
    expect(s.call("get", m + "?bogus=1"), 400)
    expect(s.call("put", m, body), 428)
    expect(s.call("put", m, body, headers=any_match), 404)
    expect(s.call("put", m + "?bogus=1", body, headers=none_match), 400)
    expect(s.call("put", m, {**body, "security": "ssl"}, headers=none_match), 400)
    expect(s.call("put", m, {"pad": "a" * 9_000}, headers=none_match), 413)
    # A user needs a password; with none, its password would go in the clear.
    nopw = expect(s.call("put", m, {**body, "user": "salsa"}, headers=none_match), 400)
    if [e.get("name") for e in nopw.get("errors", [])] != ["/password"]:
        raise FlowError(f"a user without a password answered {short(nopw)}")
    clear = expect(s.call("put", m, {**signed, "security": "none"}, headers=none_match), 400)
    if [e.get("name") for e in clear.get("errors", [])] != ["/user"]:
        raise FlowError(f"a user with security none answered {short(clear)}")
    made = expect(s.call("put", m, signed, headers=none_match), 201)
    app = made.get("app") or {}
    if (made.get("in_use") != "app" or app.get("password", {}).get("set") is not True
            or made.get("etag") != app.get("etag") or "openapi-mail-password" in json.dumps(made)):
        raise FlowError(f"admin_mail_put answered {short(made)}")
    expect(s.call("put", m, signed, headers=none_match), 412)
    # A new host needs the password again: the kept one is never sent somewhere new.
    moved = expect(s.call("put", m, {**body, "user": "salsa", "host": "127.0.0.2"}, headers={"If-Match": made["etag"]}), 400)
    if [e.get("name") for e in moved.get("errors", [])] != ["/password"]:
        raise FlowError(f"a new host without the password answered {short(moved)}")
    changed = expect(s.call("put", m, {**body, "user": "salsa", "from": "other@example.test"},
                            headers={"If-Match": made["etag"]}), 200)
    expect(s.call("put", m, body, headers={"If-Match": made["etag"]}), 412)
    if expect(s.call("get", m), 200) != changed:
        raise FlowError("admin_mail_get doesn't answer what admin_mail_put did")
    # --dev's principal has no email: the test says so, and sends nothing.
    expect(s.call("post", m + "/test?bogus=1"), 400)
    tested = expect(s.call("post", m + "/test"), 200)
    if tested.get("sent") is not False or tested.get("to") is not None or "verified email" not in tested.get("message", ""):
        raise FlowError(f"admin_mail_test answered {short(tested)} for --dev's principal")
    expect(s.call("delete", m), 428)
    expect(s.call("delete", m, headers={"If-Match": made["etag"]}), 412)
    expect(s.call("delete", m + "?bogus=1", headers=any_match), 400)
    expect(s.call("delete", m, headers={"If-Match": changed["etag"]}), 204)
    expect(s.call("delete", m, headers=any_match), 404)


def speech_flows(s):
    """Every status of speech to text's operations, as the dev principal, an admin in --dev: off, so
    no clip is taken; on, by a provider that can transcribe (OpenAI's, at a port where nothing
    listens), by the tag read; a clip refused for its type, its emptiness and its size, and one
    taken, whose answer says why it has no words; then off again."""
    a = "/admin/speech"
    t = "/speech/transcriptions"
    webm = {"Content-Type": "audio/webm;codecs=opus"}
    clip = b"\x1aE\xdf\xa3" + b"openapi-clip" * 100
    off = expect(s.call("get", a), 200)
    if off.get("provider") is not None or off.get("model") is not None or not off.get("etag"):
        raise FlowError(f"admin_speech_get answered {short(off)} with speech off")
    expect(s.call("get", a + "?bogus=1"), 400)
    expect(s.call("post", t, clip, headers=webm), 403)
    expect(s.call("put", a, {"provider": None}), 428)
    expect(s.call("put", a, {"provider": None}, headers={"If-None-Match": "*"}), 412)
    expect(s.call("put", a + "?bogus=1", {"provider": None}, headers={"If-Match": off["etag"]}), 400)
    expect(s.call("put", a, {"provider": None, "pad": "a" * 5_000}, headers={"If-Match": off["etag"]}), 413)
    expect(s.call("put", a, {"provider": "no-such-provider"}, headers={"If-Match": off["etag"]}), 400)
    p = "/admin/providers/openapi-speech"
    expect(s.call("put", p, {"kind": "openai", "model": "gpt-6.2-sol", "base_url": "http://127.0.0.1:9/v1",
                             "roles": [], "key": "openapi-speech-key"}, headers={"If-None-Match": "*"}), 201)
    on = expect(s.call("put", a, {"provider": "openapi-speech"}, headers={"If-Match": off["etag"]}), 200)
    if on.get("provider") != "openapi-speech" or on.get("model") != "gpt-4o-transcribe" or on.get("etag") == off["etag"]:
        raise FlowError(f"admin_speech_put answered {short(on)}")
    expect(s.call("put", a, {"provider": None}, headers={"If-Match": off["etag"]}), 412)
    if expect(s.call("get", "/providers"), 200).get("speech") is not True:
        raise FlowError("provider_list doesn't say speech is on")
    expect(s.call("post", t + "?bogus=1", clip, headers=webm), 400)
    expect(s.call("post", t, clip, headers={"Content-Type": "text/plain"}), 400)
    expect(s.call("post", t, b"", headers=webm), 400)
    big = expect(s.call("post", t, b"a" * (2 * 1024 * 1024 + 1), headers=webm), 413)
    if "at most 2 minutes" not in (big or {}).get("detail", ""):
        raise FlowError(f"a clip over the limit answered {short(big)}")
    heard = expect(s.call("post", t, clip, headers=webm), 200)
    if heard.get("text") is not None or not heard.get("trouble"):
        raise FlowError(f"speech_transcribe with a provider that can't answer answered {short(heard)}")
    expect(s.call("put", a, {"provider": None}, headers={"If-Match": on["etag"]}), 200)
    expect(s.call("delete", p, headers={"If-Match": "*"}), 204)


def node_flows(s):
    """The instance's nodes, as the dev principal, an admin in --dev: the one node this
    server is, serving (cluster-drain's word for up), and a query it doesn't take."""
    page = expect(s.call("get", "/admin/nodes"), 200)
    items = page.get("items") or []
    if len(items) != 1 or items[0].get("state") != "serving" or page.get("next_cursor") is not None:
        raise FlowError(f"admin_node_list answered {short(page)} for one server")
    expect(s.call("get", "/admin/nodes?bogus=1"), 400)
    # What needs an admin, from this node: its self-signed certificate, its outage
    # model, and no confirmation waiting.
    ops = expect(s.call("get", "/admin/operations"), 200)
    cert = ops.get("certificate") or {}
    if (ops.get("node") != items[0]["name"] or ops.get("confirmations") != []
            or cert.get("kind") != "self_signed" or cert.get("due") is not False
            or (ops.get("outage") or {}).get("fenced") is not False):
        raise FlowError(f"admin_operations_get answered {short(ops)} for one --dev server")
    expect(s.call("get", "/admin/operations?bogus=1"), 400)
    # This server is the last node serving, drained only with `last` (409 without); a member that
    # isn't a boolean, a query, and a body over 1,024 bytes are refused; undrained, it serves again.
    name = items[0]["name"]
    expect(s.call("post", f"/admin/nodes/{name}/drain", {}), 409)
    expect(s.call("post", f"/admin/nodes/{name}/drain", {"last": 1}), 400)
    expect(s.call("post", f"/admin/nodes/{name}/drain?x=1", {}), 400)
    expect(s.call("post", f"/admin/nodes/{name}/drain", {"last": True, "pad": "x" * 2000}), 413)
    drained = expect(s.call("post", f"/admin/nodes/{name}/drain", {"last": True}), 200)
    if drained.get("draining") is not True:
        raise FlowError(f"admin_node_drain answered {short(drained)}")
    expect(s.call("post", f"/admin/nodes/{name}/undrain?x=1"), 400)
    served = expect(s.call("post", f"/admin/nodes/{name}/undrain"), 200)
    if served.get("draining") is not False:
        raise FlowError(f"admin_node_undrain answered {short(served)}")


def runs_flows(s):
    """Agents in the app: an admin's LLM provider (the dev principal, an admin in --dev), set up, changed and
    removed; and the dev user's runs (--dev's browser): one on closed-port, which its runner can't
    open, so it fails at once, followed and stopped (an ended run's stop answers it as it is). A
    confirmation needs a held act (UNEXERCISED, above)."""
    none_match, any_match = {"If-None-Match": "*"}, {"If-Match": "*"}
    p = "/admin/providers/openapi-llm"
    body = {"kind": "anthropic", "model": "claude-opus-5-5", "base_url": "http://127.0.0.1:9", "roles": []}
    keyed = {**body, "key": "sk-openapi-000000000000"}
    expect(s.call("get", "/admin/providers"), 200)
    expect(s.call("get", "/admin/providers?bogus=1"), 400)
    expect(s.call("put", p, keyed), 428)
    expect(s.call("put", p, keyed, headers=any_match), 404)
    expect(s.call("put", p, body, headers=none_match), 400)
    expect(s.call("put", "/admin/providers/Bad_Name", keyed, headers=none_match), 400)
    expect(s.call("put", p, {**keyed, "base_url": "http://10.0.0.1"}, headers=none_match), 400)
    # The body's most is 73,728 bytes, so that 64 KiB of CA certificates fit.
    expect(s.call("put", p, {"pad": "a" * 74_000}, headers=none_match), 413)
    not_pem = expect(s.call("put", p, {**keyed, "ca_certificates": "not a certificate"}, headers=none_match), 400)
    if [e.get("name") for e in not_pem.get("errors", [])] != ["/ca_certificates"]:
        raise FlowError(f"CA certificates that aren't PEM answered {short(not_pem)}")
    made = expect(s.call("put", p, keyed, headers=none_match), 201)
    if made.get("key") != {"set": True, "updated_at": made.get("updated_at")} or "sk-openapi" in json.dumps(made):
        raise FlowError(f"admin_provider_put answered {short(made)}")
    expect(s.call("put", p, keyed, headers=none_match), 412)
    # Nothing listens at its base URL: the test says so, naming the provider.
    expect(s.call("post", p + "/test?bogus=1"), 400)
    expect(s.call("post", "/admin/providers/no-such-llm/test"), 404)
    tested = expect(s.call("post", p + "/test"), 200)
    if tested["ok"] or "openapi-llm" not in tested["message"]:
        raise FlowError(f"admin_provider_test answered {short(tested)}")
    # A new base URL needs the key again: the kept one is never sent to a new address.
    moved = expect(s.call("put", p, {**body, "base_url": "http://127.0.0.1:10"}, headers={"If-Match": made["etag"]}), 400)
    if [e.get("name") for e in moved.get("errors", [])] != ["/key"]:
        raise FlowError(f"a new base URL without a key answered {short(moved)}")
    # CA certificates null are none, as the provider has: no change, so no key, and the same tag.
    same = expect(s.call("put", p, {**body, "ca_certificates": None}, headers={"If-Match": made["etag"]}), 200)
    if same.get("etag") != made["etag"] or same.get("settings", {}).get("ca_certificates") != "":
        raise FlowError(f"CA certificates null answered {short(same)}")
    changed = expect(s.call("put", p, {**body, "model": "claude-sonnet-5-5"}, headers={"If-Match": made["etag"]}), 200)
    expect(s.call("put", p, body, headers={"If-Match": made["etag"]}), 412)
    expect(s.call("get", "/providers", auth=None), 200)
    expect(s.call("get", "/providers?bogus=1", auth=None), 400)
    expect(s.call("get", "/runs", auth=None), 200)
    expect(s.call("get", "/runs?bogus=1", auth=None), 400)
    run_body = {"task": "openapi", "target": "closed-port", "provider": "openapi-llm"}
    expect(s.call("post", "/runs?bogus=1", run_body, auth=None), 400)
    expect(s.call("post", "/runs", {**run_body, "task": ""}, auth=None), 400)
    expect(s.call("post", "/runs", {**run_body, "pad": "a" * 17_000}, auth=None), 413)
    # A start's key: the same start again is its run, and another with it is refused.
    keyed = {**run_body, "start_key": "openapi-1"}
    expect(s.call("post", "/runs", {**run_body, "start_key": "no spaces"}, auth=None), 400)
    run = expect(s.call("post", "/runs", keyed, auth=None), 201)
    again = expect(s.call("post", "/runs", keyed, auth=None), 200)
    if again["id"] != run["id"]:
        raise FlowError(f"a start sent again with its key answered {short(again)}")
    other = expect(s.call("post", "/runs", {**keyed, "task": "another"}, auth=None), 409)
    if run["id"] not in other.get("detail", ""):
        raise FlowError(f"a key given to another start answered {short(other)}")
    r, none = f"/runs/{run['id']}", "/runs/ru-000000000000000000000000"
    expect(s.call("get", r + "/events?wait_ms=99999", auth=None), 400)
    expect(s.call("get", none + "/events", auth=None), 404)
    expect(s.call("get", r + "/events?wait_ms=2000", auth=None), 200)
    expect(s.call("post", r + "/stop?bogus=1", auth=None), 400)
    expect(s.call("post", none + "/stop", auth=None), 404)
    stopped = expect(s.call("post", r + "/stop", auth=None), 200)
    if stopped.get("state") not in ("failed", "stopped"):
        raise FlowError(f"run_stop answered {short(stopped)}")
    d = r + "/confirmations/ap-000000000000000000000000"
    expect(s.call("get", d + "?bogus=1", auth=None), 400)
    expect(s.call("get", d, auth=None), 404)
    expect(s.call("post", d + "?bogus=1", {"decision": "confirm"}, auth=None), 400)
    expect(s.call("post", d, {"decision": "maybe"}, auth=None), 400)
    expect(s.call("post", d, {"decision": "confirm", "x": "a" * 17_000}, auth=None), 413)
    expect(s.call("post", d, {"decision": "confirm"}, auth=None), 404)
    m = r + "/messages"
    expect(s.call("post", m + "?bogus=1", {"text": "hello"}, auth=None), 400)
    expect(s.call("post", m, {"text": "  "}, auth=None), 400)
    expect(s.call("post", m, {"text": "hello", "x": "a" * 17_000}, auth=None), 413)
    expect(s.call("post", none + "/messages", {"text": "hello"}, auth=None), 404)
    # The run ended (stopped above): a message to it is stale.
    expect(s.call("post", m, {"text": "hello"}, auth=None), 412)
    # An ended run doesn't sleep, so its wake is stale.
    expect(s.call("post", r + "/wake?bogus=1", auth=None), 400)
    expect(s.call("post", none + "/wake", auth=None), 404)
    expect(s.call("post", r + "/wake", auth=None), 412)
    # Nor does it stay put on an action nobody confirmed.
    expect(s.call("post", r + "/ask-again?bogus=1", auth=None), 400)
    expect(s.call("post", none + "/ask-again", auth=None), 404)
    expect(s.call("post", r + "/ask-again", auth=None), 412)
    # An ended run doesn't wait for a reply, so its end is stale.
    expect(s.call("post", r + "/done?bogus=1", auth=None), 400)
    expect(s.call("post", none + "/done", auth=None), 404)
    expect(s.call("post", r + "/done", auth=None), 412)
    elsewhere_flows(s, run["id"])
    # A run from a skill, on this provider.
    skills_flows(s)
    expect(s.call("delete", p), 428)
    expect(s.call("delete", p, headers={"If-Match": made["etag"]}), 412)
    expect(s.call("delete", p + "?bogus=1", headers=any_match), 400)
    expect(s.call("delete", p, headers={"If-Match": changed["etag"]}), 204)
    expect(s.call("delete", p, headers=any_match), 404)


def elsewhere_flows(s, ended):
    """cluster-runs (from runs_flows): a command to a run going that another node drives, which
    didn't answer, is 503 busy. This --dev server is one node, so the flows write such a run into
    the store, as that node would: the run `ended`'s row and card copied under a new id, going
    (`running`), and its head (`run_heads`) naming as its driver a node the store doesn't know (a
    node that is gone). Its stop,
    confirmation, decision, message, wake and end each answer 503, and the rows are removed."""
    gone, rid = "openapi-gone-node", "ru-0000000000000000000000f1"
    db = sqlite3.connect(s.state / "salsa.db", timeout=5)
    with db:
        db.execute("INSERT INTO runs (id, owner, spec, state, tokens, created_at, unread) "
                   "SELECT ?, owner, spec, 'running', 0, created_at, '[]' FROM runs WHERE id = ?", (rid, ended))
        db.execute("INSERT INTO run_heads (run, node, card) SELECT ?, ?, card FROM run_heads WHERE run = ?",
                   (rid, gone, ended))
    try:
        r = f"/runs/{rid}"
        for answer in (s.call("post", r + "/stop", auth=None),
                       s.call("get", r + "/confirmations/ap-000000000000000000000000", auth=None),
                       s.call("post", r + "/confirmations/ap-000000000000000000000000", {"decision": "confirm"}, auth=None),
                       s.call("post", r + "/messages", {"text": "hello"}, auth=None),
                       s.call("post", r + "/ask-again", auth=None),
                       s.call("post", r + "/wake", auth=None),
                       s.call("post", r + "/done", auth=None)):
            busy = expect(answer, 503)
            if busy.get("code") != "busy" or gone not in busy.get("detail", ""):
                raise FlowError(f"a command to a run on a gone node answered {short(busy)}")
    finally:
        with db:
            for table, column in (("run_heads", "run"), ("runs", "id")):
                db.execute(f"DELETE FROM {table} WHERE {column} = ?", (rid,))
        db.close()


def skills_flows(s):
    """agent-skills (from runs_flows, while its provider is set up): the dev user's skill (--dev's browser, an admin), made, read, changed (its
    version counts up), run from on closed-port with its input (the run names the skill, and fails
    at once, as runs_flows' does), and removed. A 403 is a foreign Origin's, as for every
    operation; one for a skill not the caller's needs a second person, login mode's (the Rust
    tests reach it)."""
    none_match, any_match = {"If-None-Match": "*"}, {"If-Match": "*"}
    p = "/skills/openapi-skill"
    body = {"description": "Say where you are", "instructions": "Run `hostname` and say {where}.",
            "targets": ["closed-port"], "inputs": ["where"]}
    expect(s.call("get", "/skills", auth=None), 200)
    expect(s.call("get", "/skills?bogus=1", auth=None), 400)
    expect(s.call("get", p, auth=None), 404)
    expect(s.call("get", "/skills/Bad_Name", auth=None), 400)
    expect(s.call("put", p, body, auth=None), 428)
    expect(s.call("put", p, body, headers=any_match, auth=None), 404)
    expect(s.call("put", p, {**body, "inputs": ["Where"]}, headers=none_match, auth=None), 400)
    expect(s.call("put", p, {**body, "description": "two\nlines"}, headers=none_match, auth=None), 400)
    expect(s.call("put", p, {**body, "targets": ["closed-port", "no-such-target"]}, headers=none_match, auth=None), 400)
    expect(s.call("put", p, {**body, "instructions": "a" * 90_000}, headers=none_match, auth=None), 413)
    made = expect(s.call("put", p, body, headers=none_match, auth=None), 201)
    if made.get("version") != 1 or made.get("owner") != "dev" or made.get("editable") is not True:
        raise FlowError(f"skill_put answered {short(made)}")
    expect(s.call("put", p, body, headers=none_match, auth=None), 412)
    read = expect(s.call("get", p, auth=None), 200)
    changed = expect(s.call("put", p, {**body, "description": "Say it"}, headers={"If-Match": read["etag"]}, auth=None), 200)
    if changed.get("version") != 2:
        raise FlowError(f"a changed skill answered {short(changed)}")
    expect(s.call("put", p, body, headers={"If-Match": made["etag"]}, auth=None), 412)
    kept = expect(s.call("get", p + "/versions", auth=None), 200)["items"]
    if [(v["version"], v["description"]) for v in kept] != [(1, body["description"])]:
        raise FlowError(f"skill_versions answered {short(kept)}")
    expect(s.call("get", p + "/versions?bogus=1", auth=None), 400)
    expect(s.call("get", "/skills/no-such-skill/versions", auth=None), 404)
    run_body = {"skill": "openapi-skill", "target": "closed-port", "inputs": {"where": "here"}, "provider": "openapi-llm"}
    expect(s.call("post", "/runs", {**run_body, "inputs": {}}, auth=None), 400)
    run = expect(s.call("post", "/runs", run_body, auth=None), 201)
    if run.get("skill") != {"name": "openapi-skill", "version": 2, "inputs": {"where": "here"}, "corrected": False}:
        raise FlowError(f"a run from a skill answered {short(run)}")
    expect(s.call("post", f"/runs/{run['id']}/stop", auth=None), 200)
    # A draft from a step on a 1 x 1 screen. The provider (port 9) can't answer, so the draft is
    # null and the trouble says why.
    d = "/skill-drafts"
    dot = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII="
    demo = {"provider": "openapi-llm", "target": "closed-port", "steps": [{"action": "click", "x": 0, "y": 0, "screen": dot}]}
    expect(s.call("post", d + "?bogus=1", demo, auth=None), 400)
    bad = expect(s.call("post", d, {**demo, "steps": [{"action": "click", "x": 1, "y": 0, "screen": dot}]}, auth=None), 400)
    if [e.get("name") for e in bad.get("errors", [])] != ["/steps/0/x"]:
        raise FlowError(f"a click off the screen answered {short(bad)}")
    expect(s.call("post", d, {**demo, "target": "no-such-target"}, auth=None), 400)
    expect(s.call("post", d, {**demo, "pad": "a" * 25_200_000}, auth=None), 413)
    drafted = expect(s.call("post", d, demo, auth=None), 200)
    if drafted.get("draft") is not None or not drafted.get("trouble"):
        raise FlowError(f"skill_draft with a provider that can't answer answered {short(drafted)}")
    # Words alone, or a skill with what to change in it, are enough; a secret comes without its text,
    # and a run read for it is the caller's own.
    current = {k: body[k] for k in ("description", "instructions", "inputs", "targets")} | {"name": "openapi-skill"}
    for taught in ({"about": "Say where you are."}, {"about": "Say it twice.", "skill": current, "run": run["id"]},
                   {**demo, "steps": [{"action": "type", "secret": True, "screen": dot}, {"action": "key", "keys": "Return"}]}):
        told = expect(s.call("post", d, {"provider": "openapi-llm", **taught}, auth=None), 200)
        if told.get("draft") is not None or told.get("questions") != [] or not told.get("trouble"):
            raise FlowError(f"skill_draft with a provider that can't answer answered {short(told)}")
    for taught, at in (({}, "/steps"), ({"skill": current}, "/about"), ({"about": "x", "skill": current, "run": "ru-0"}, "/run"),
                       ({**demo, "steps": [{"action": "type", "secret": True, "text": "x"}]}, "/steps/0/text")):
        bad = expect(s.call("post", d, taught, auth=None), 400)
        if [e.get("name") for e in bad.get("errors", [])] != [at]:
            raise FlowError(f"skill_draft of {short(taught)} answered {short(bad)}")
    expect(s.call("delete", p, auth=None), 428)
    expect(s.call("delete", p, headers={"If-Match": made["etag"]}, auth=None), 412)
    expect(s.call("delete", p + "?bogus=1", headers=any_match, auth=None), 400)
    expect(s.call("delete", p, headers={"If-Match": changed["etag"]}, auth=None), 204)
    expect(s.call("delete", p, headers=any_match, auth=None), 404)


def lease_flows(s):
    """The dev agent's session on dev-ssh, paused and handed back by --dev's browser (the dev
    user, whose agent dev is); a take-over for a slot that doesn't watch it is 409, a session
    that is no agent's of theirs 404, and a query, a bad body and a large one are 400, 400 and
    413."""
    opened = expect(s.call("post", "/sessions", {"target": "dev-ssh", "open_key": "lease:1"}), 201)
    h = opened["handle"]
    lease = f"/me/agent-sessions/{h}/lease"
    expect(s.call("post", lease + "?bogus=1", {"op": "pause"}, auth=None), 400)
    expect(s.call("post", lease, {"op": "bogus"}, auth=None), 400)
    expect(s.call("post", lease, {"op": "pause", "pad": "a" * 5_000}, auth=None), 413)
    expect(s.call("post", "/me/agent-sessions/sh-000000000000000000000000/lease", {"op": "pause"}, auth=None), 404)
    paused = expect(s.call("post", lease, {"op": "pause"}, auth=None), 200)
    if paused.get("handle") != h or (paused.get("lease") or {}).get("state") != "paused":
        raise FlowError(f"agent_session_lease answered {short(paused)} for a pause")
    expect(s.call("post", lease, {"op": "take_over", "viewer": "vw-none"}, auth=None), 409)
    back = expect(s.call("post", lease, {"op": "hand_back"}, auth=None), 200)
    if (back.get("lease") or {}).get("state") != "agent":
        raise FlowError(f"agent_session_lease answered {short(back)} for a hand-back")
    expect(s.call("delete", f"/sessions/{h}"), 204)


def approval_flows(s):
    """--dev's browser (the dev user, whose agent dev is) reads its pending confirmations (none:
    these flows hold no call) and its agent's sessions (one open on dev-ssh, in the list); an
    unknown confirmation is 404 to read, decide and see; queries, bodies and a large body are
    refused."""
    expect(s.call("get", "/me/approvals?bogus=1", auth=None), 400)
    listed = expect(s.call("get", "/me/approvals", auth=None), 200)
    if listed.get("items") != []:
        raise FlowError(f"approval_list answered {short(listed)} with no call held")
    one = "/me/approvals/ap-000000000000000000000000"
    expect(s.call("get", one + "?bogus=1", auth=None), 400)
    expect(s.call("get", one, auth=None), 404)
    expect(s.call("get", one + "/screen?bogus=1", auth=None), 400)
    expect(s.call("get", one + "/screen", auth=None), 404)
    expect(s.call("post", one + "?bogus=1", {"decision": "confirm"}, auth=None), 400)
    expect(s.call("post", one, {"decision": "maybe"}, auth=None), 400)
    expect(s.call("post", one, {"decision": "confirm", "pad": "a" * 5_000}, auth=None), 413)
    expect(s.call("post", one, {"decision": "confirm"}, auth=None), 404)
    opened = expect(s.call("post", "/sessions", {"target": "dev-ssh", "open_key": "approvals:1"}), 201)
    h = opened["handle"]
    expect(s.call("get", "/me/agent-sessions?bogus=1", auth=None), 400)
    sessions = expect(s.call("get", "/me/agent-sessions", auth=None), 200)
    if not any(i.get("handle") == h and i.get("agent") == "dev" for i in sessions.get("items") or []):
        raise FlowError(f"agent_session_list answered {short(sessions)} without dev's session {h}")
    expect(s.call("get", "/me/waiting?bogus=1", auth=None), 400)
    expect(s.call("get", "/me/waiting?wait_ms=25001", auth=None), 400)
    waiting = expect(s.call("get", "/me/waiting", auth=None), 200)
    if not any(i.get("handle") == h for i in waiting.get("sessions") or []):
        raise FlowError(f"waiting_get answered {short(waiting)} without dev's session {h}")
    same = expect(s.call("get", f"/me/waiting?after={waiting['version']}&wait_ms=100", auth=None), 200)
    if same != {"version": waiting["version"], "approvals": None, "sessions": None, "runs": None,
                "ended_cursor": None, "run_ids": None}:
        raise FlowError(f"waiting_get answered {short(same)} with nothing changed")
    expect(s.call("delete", f"/sessions/{h}"), 204)


def mine_flows(s):
    """What --dev's browser, which isn't a person who signs in, gets from a person's apps and tokens
    (a query's 400, a body's 413 and 400, then 403), and the dev agent's own kill switch: dev is
    killed (its sessions close) and lifted again, so the calls after it run. Then the consent page's
    two, which --dev's browser gets the same of."""
    for path in ("/me/apps", "/me/connector-tokens"):
        expect(s.call("get", path + "?bogus=1", auth=None), 400)
        expect(s.call("get", path + "?limit=0", auth=None), 400)
        expect(s.call("get", path, auth=None), 403)
    any_match = {"If-Match": "*"}
    for path in ("/me/apps/g-000000000000000000000000", "/me/connector-tokens/ct-000000000000000000000000"):
        expect(s.call("delete", path + "?bogus=1", auth=None, headers=any_match), 400)
        expect(s.call("delete", path, auth=None), 428)
        expect(s.call("delete", path, auth=None, headers=any_match), 403)
    good = {"name": "openapi", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 300}
    expect(s.call("post", "/me/connector-tokens?bogus=1", good, auth=None), 400)
    expect(s.call("post", "/me/connector-tokens", {**good, "name": "a" * 5_000}, auth=None), 413)
    expect(s.call("post", "/me/connector-tokens", {**good, "tools": ["sudo"]}, auth=None), 400)
    expect(s.call("post", "/me/connector-tokens", {**good, "ttl_s": 5}, auth=None), 400)
    expect(s.call("post", "/me/connector-tokens", good, auth=None), 403)
    expect(s.call("post", "/me/agents/sp-000000000000000000000000/kill", auth=None), 404)
    expect(s.call("post", "/me/agents/sp-000000000000000000000000/lift", auth=None), 404)
    expect(s.call("post", "/me/agents/dev/kill?bogus=1", auth=None), 400)
    expect(s.call("post", "/me/agents/dev/kill", {"reason": "a" * 5_000}, auth=None), 413)
    expect(s.call("post", "/me/agents/dev/kill", {"reason": 7}, auth=None), 400)
    expect(s.call("post", "/me/agents/dev/lift?bogus=1", auth=None), 400)
    killed = expect(s.call("post", "/me/agents/dev/kill", {"reason": "openapi"}, auth=None), 200)
    lifted = s.call("post", "/me/agents/dev/lift", auth=None)
    if killed.get("agent") != "dev" or killed.get("kind") != "dev":
        raise FlowError(f"agent_kill answered {short(killed)} for dev")
    expect(lifted, 204)
    expect(s.call("post", "/me/agents/dev/lift", auth=None), 204)
    # An authorization request, read and decided: a query's 400, a body's 413 and 400, then
    # --dev's browser's 403.
    rq = "/me/authorization-requests/" + "A" * 43
    expect(s.call("get", rq + "?bogus=1", auth=None), 400)
    expect(s.call("get", rq, auth=None), 403)
    expect(s.call("post", rq + "?bogus=1", {"decision": "deny"}, auth=None), 400)
    expect(s.call("post", rq, {"decision": "deny", "x": "a" * 5_000}, auth=None), 413)
    expect(s.call("post", rq, {"decision": "maybe"}, auth=None), 400)
    expect(s.call("post", rq, {"decision": "deny", "targets": ["dev-ssh"]}, auth=None), 400)
    expect(s.call("post", rq, {"decision": "allow", "targets": ["dev-ssh"]}, auth=None), 403)


def limited(server):
    """On `server`, whose dev agent may make one call a minute, makes that call, then has every
    operation answer 429 rate_limited. The budget is one call so that no speed is assumed: it never
    holds more than one, and it has one again only a minute after a call it answered, so a call
    that follows another within the minute is refused however slowly the machine makes them. Each
    operation gets a request that changes nothing, until it answers 429 (at most 5 tries: a try
    that comes a minute after the last answered call is answered too). Every 429 carries a
    Retry-After of whole seconds, at least 1, and its message ends with `retry after S s`."""
    first = server.call("get", "/sessions")
    if first["status"] != 200:
        bad(f"limited: {where(first)}: the dev agent's first call, which its budget of one holds, wasn't answered 200")
        return
    requests = {
        "session_open": ("post", "/sessions", {}),
        "session_list": ("get", "/sessions", None),
        "session_close": ("delete", f"/sessions/{H0}", None),
        "shell_run": ("post", f"/sessions/{H0}/jobs", {}),
        "shell_write": ("post", f"/sessions/{H0}/jobs/{J0}", {}),
        "get_openapi": ("get", "/openapi.json", None),
        "fs_read": ("post", f"/sessions/{H0}/fs/read", {}),
        "fs_write": ("post", f"/sessions/{H0}/fs/write", {}),
        "observe": ("post", f"/sessions/{H0}/observe", {}),
        "act": ("post", f"/sessions/{H0}/act", {"actions": [{"type": "wait", "ms": 0}]}),
        "wait_event": ("post", f"/sessions/{H0}/wait", {}),
        "request_human": ("post", f"/sessions/{H0}/request-human", {}),
        "annotate": ("post", f"/sessions/{H0}/annotate", {"clear": True}),
        "target_register": ("post", "/targets", {}),
        "target_remove": ("delete", "/targets/sbx-none", None),
        "embed_ticket": ("post", "/embed/tickets", {}),
        "embed_events": ("get", "/embed/events", None),
        "embed_playback": ("post", "/embed/playback", {}),
        "embed_files": ("post", "/embed/files", {}),
        # The conventions' operations a DPoP token calls (the others take no token, and a
        # browser's calls aren't an agent's).
        "me": ("get", "/me", None),
        "target_list": ("get", "/targets", None),
        "target_get": ("get", "/targets/sbx-none", None),
        # The admin operations, by DPoP (the dev principal).
        "admin_target_list": ("get", "/admin/targets", None),
        "admin_target_get": ("get", "/admin/targets/sbx-none", None),
        "admin_target_put": ("put", "/admin/targets/sbx-none", {}),
        "admin_target_delete": ("delete", "/admin/targets/sbx-none", None),
        "admin_target_client_code": ("post", "/admin/targets/sbx-none/client/code", None),
        "admin_secret_list": ("get", "/admin/secrets", None),
        "admin_secret_put": ("put", "/admin/secrets/sbx-none", {}),
        "admin_secret_delete": ("delete", "/admin/secrets/sbx-none", None),
        # The preferences, by DPoP (the dev principal).
        "preferences_get": ("get", "/me/preferences", None),
        "preferences_put": ("put", "/me/preferences", {}),
        # Users and roles, by DPoP (the dev principal). The passkey operations take no token.
        "admin_user_list": ("get", "/admin/users", None),
        "admin_user_get": ("get", f"/admin/users/{U0}", None),
        "admin_user_put": ("put", f"/admin/users/{U0}", {}),
        "admin_user_delete": ("delete", f"/admin/users/{U0}", None),
        "admin_role_list": ("get", "/admin/roles", None),
        # The recordings, by DPoP (the dev principal).
        "recording_list": ("get", "/recordings", None),
        "recording_get": ("get", f"/recordings/{S0}", None),
        "recording_cast": ("get", f"/recordings/{S0}/cast", None),
        "recording_records": ("get", f"/recordings/{S0}/records", None),
        "recording_lines": ("get", f"/recordings/{S0}/lines?first=0&count=1", None),
        "recording_video": ("get", f"/recordings/{S0}/video", None),
        "recording_checkpoint": ("get", f"/recordings/{S0}/checkpoint?at_ms=0", None),
        "recording_trajectory": ("get", f"/recordings/{S0}/trajectory", None),
        "recording_image": ("get", f"/recordings/{S0}/image?sha256={'0' * 64}", None),
        # The live sessions and the audit log, by DPoP (the dev principal).
        "live_session_list": ("get", "/live-sessions", None),
        "live_session_thumbnail": ("get", f"/live-sessions/{S0}/thumbnail", None),
        "admin_live_session_end": ("post", f"/admin/live-sessions/{S0}/end", None),
        "audit_list": ("get", "/audit?limit=1", None),
        "audit_export": ("get", "/audit/export?action=nothing.matches", None),
        # Agents' access, an admin's, by DPoP (the dev principal).
        "admin_principal_list": ("get", "/admin/principals", None),
        "admin_principal_get": ("get", "/admin/principals/no-such-bot", None),
        "admin_principal_needs": ("get", "/admin/principals/no-such-bot/needs?target=t", None),
        "admin_principal_put": ("put", "/admin/principals/no-such-bot", {}),
        "admin_principal_delete": ("delete", "/admin/principals/no-such-bot", None),
        "admin_policy_get": ("get", "/admin/policy", None),
        "admin_policy_put": ("put", "/admin/policy", {}),
        "admin_policy_check": ("post", "/admin/policy/check", {}),
        "admin_host_fetch": ("post", "/admin/host-fetch", {}),
        # By DPoP (the dev principal).
        "admin_invitation_list": ("get", "/admin/invitations", None),
        "admin_invitation_create": ("post", "/admin/invitations", {}),
        "admin_invitation_withdraw": ("delete", "/admin/invitations/i-000000000000000000000000", None),
        "admin_email_grant": ("post", "/admin/grants", {}),
        "admin_kill_list": ("get", "/admin/kills", None),
        "admin_agent_kill": ("post", "/admin/agents/sp-000000000000000000000000/kill", None),
        "admin_agent_lift": ("post", "/admin/agents/sp-000000000000000000000000/lift", None),
        # By DPoP (the dev principal).
        "admin_client_list": ("get", "/admin/clients", None),
        "admin_client_put": ("put", "/admin/clients/no-such-app", {}),
        "admin_client_delete": ("delete", "/admin/clients/no-such-app", None),
        "admin_connector_token_list": ("get", "/admin/connector-tokens", None),
        "admin_connector_token_revoke": ("delete", "/admin/connector-tokens/ct-000000000000000000000000", None),
        "admin_settings_get": ("get", "/admin/settings", None),
        # Agents in the app: providers, by DPoP (the dev principal).
        "admin_provider_list": ("get", "/admin/providers", None),
        "admin_provider_put": ("put", "/admin/providers/no-such-llm", {}),
        "admin_provider_delete": ("delete", "/admin/providers/no-such-llm", None),
        "admin_provider_test": ("post", "/admin/providers/no-such-llm/test", None),
        # By DPoP (the dev principal).
        "admin_mail_get": ("get", "/admin/mail", None),
        "admin_mail_put": ("put", "/admin/mail", {}),
        "admin_mail_delete": ("delete", "/admin/mail", None),
        "admin_mail_test": ("post", "/admin/mail/test", None),
        # By DPoP (the dev principal).
        "admin_speech_get": ("get", "/admin/speech", None),
        "admin_speech_put": ("put", "/admin/speech", {}),
        "speech_transcribe": ("post", "/speech/transcriptions", None),
        # By DPoP (the dev principal).
        "admin_node_list": ("get", "/admin/nodes", None),
        "admin_operations_get": ("get", "/admin/operations", None),
        "admin_node_drain": ("post", "/admin/nodes/no-such-node/drain", {}),
        "admin_node_undrain": ("post", "/admin/nodes/no-such-node/undrain", None),
        # By DPoP (the dev principal).
        "target_group_list": ("get", "/target-groups", None),
        "admin_target_group_list": ("get", "/admin/target-groups", None),
        "admin_target_group_get": ("get", "/admin/target-groups/no-such-group", None),
        "admin_target_group_put": ("put", "/admin/target-groups/no-such-group", {}),
        "admin_target_group_delete": ("delete", "/admin/target-groups/no-such-group", None),
        "admin_target_group_move": ("post", "/admin/target-groups/no-such-group/move", {}),
        "admin_target_group_set": ("post", "/admin/targets/no-such-target/group", {}),
        # By DPoP (the dev principal).
        "admin_target_rename": ("post", "/admin/targets/no-such-target/rename", {}),
        # By DPoP (the dev principal).
        "admin_client_key_list": ("get", "/admin/client-keys", None),
        "admin_client_key_make": ("post", "/admin/client-keys", {}),
        "admin_client_key_revoke": ("post", "/admin/client-keys/ek-000000000000/revoke", None),
        "admin_client_waiting_list": ("get", "/admin/waiting-computers", None),
        "admin_client_admit": ("post", "/admin/targets/no-such-target/client/admit", None),
        "admin_client_refuse": ("post", "/admin/targets/no-such-target/client/refuse", None),
        # By DPoP (the dev principal).
        "admin_client_updates_get": ("get", "/admin/client-updates", None),
        # Test connection: by DPoP (the dev principal).
        "admin_target_test": ("post", "/admin/targets/no-such-target/test", None),
        # By DPoP (the dev principal).
        "admin_ssh_user_ca_get": ("get", "/admin/ssh-user-ca", None),
        "admin_field_template_list": ("get", "/admin/targets/sbx-none/templates", None),
        "admin_field_template_put": ("put", "/admin/targets/sbx-none/templates/sbx-none", {}),
        "admin_field_template_delete": ("delete", "/admin/targets/sbx-none/templates/sbx-none", None),
        # The embed kit: runs, by DPoP (an embedder's backend; here the dev principal).
        "provider_list": ("get", "/providers", None),
        "run_list": ("get", "/runs", None),
        "run_create": ("post", "/runs", {}),
        "run_events": ("get", "/runs/ru-000000000000000000000000/events", None),
        "run_stop": ("post", "/runs/ru-000000000000000000000000/stop", None),
        "run_confirmation": ("get", "/runs/ru-000000000000000000000000/confirmations/ap-000000000000000000000000", None),
        "run_decide": ("post", "/runs/ru-000000000000000000000000/confirmations/ap-000000000000000000000000", {}),
        "run_message": ("post", "/runs/ru-000000000000000000000000/messages", {}),
        "run_ask_again": ("post", "/runs/ru-000000000000000000000000/ask-again", None),
        "run_wake": ("post", "/runs/ru-000000000000000000000000/wake", None),
        "run_done": ("post", "/runs/ru-000000000000000000000000/done", None),
        # An embedder's backend's lease of its runs' sessions, by DPoP.
        "agent_session_lease": ("post", "/me/agent-sessions/sh-000000000000000000000000/lease", {}),
        # By DPoP (the dev principal).
        "skill_list": ("get", "/skills", None),
        "skill_get": ("get", "/skills/no-such-skill", None),
        "skill_versions": ("get", "/skills/no-such-skill/versions", None),
        "skill_put": ("put", "/skills/no-such-skill", {}),
        "skill_delete": ("delete", "/skills/no-such-skill", None),
        "skill_draft": ("post", "/skill-drafts", {}),
    }
    for op_id, (method, path, body) in requests.items():
        for _ in range(5):
            ex = server.call(method, path, body)
            if ex["status"] == 429:
                break
        else:
            bad(f"limited: {op_id} never answered 429 with the calls spent")
            continue
        ra = ex["retry_after"] or ""
        message = error_of(ex).get("message") or ""
        if not re.fullmatch(r"[1-9][0-9]*", ra):
            bad(f"{where(ex)}: Retry-After is {ra!r}, not whole seconds of at least 1")
        elif not message.endswith(f"; retry after {ra} s"):
            bad(f"{where(ex)}: the message {message!r} doesn't end with the Retry-After, '; retry after {ra} s'")


def live(doc_path, state, limited_state):
    doc = Doc(doc_path)
    server = Server(state)
    started = time.monotonic()
    agreement(doc, server)
    routes(server)
    auth(server)
    try:
        flows(server, doc)
    except FlowError as e:
        bad(f"the flows stopped: {e}")
    limits = Server(limited_state)
    limited(limits)
    seen = {}
    for ex in server.exchanges + limits.exchanges:
        judge(doc, ex, seen)
    for op_id, statuses in OPERATIONS.values():
        missing = sorted(statuses - {500} - {s for (o, s) in UNEXERCISED if o == op_id} - seen.get(op_id, set()))
        if missing:
            bad(f"{op_id}: no response had status {missing}; every documented status but 500 must be exercised")
    print(f"{len(server.exchanges) + len(limits.exchanges)} requests in {time.monotonic() - started:.1f} s", file=sys.stderr)


def main(argv):
    if len(argv) == 3 and argv[1] == "validate":
        validate(argv[2])
    elif len(argv) == 5 and argv[1] == "live":
        live(argv[2], argv[3], argv[4])
    else:
        print(__doc__, file=sys.stderr)
        return 2
    if problems:
        print(f"{len(problems)} problem(s)", file=sys.stderr)
        return 1
    print("ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
