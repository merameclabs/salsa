--
-- PostgreSQL database dump
--

\restrict ahN9W2U0yG3XYiWdQA57DbMvTUNhQ5CkuarwRYWfFmkDBW6TDZcjZtCbbfs3S9f

-- Dumped from database version 18.6
-- Dumped by pg_dump version 18.6

SET statement_timeout = 0;
SET lock_timeout = 0;
SET idle_in_transaction_session_timeout = 0;
SET transaction_timeout = 0;
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SELECT pg_catalog.set_config('search_path', '', false);
SET check_function_bodies = false;
SET xmloption = content;
SET client_min_messages = warning;
SET row_security = off;

--
-- Data for Name: guacamole_connection_group; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_connection_group VALUES (1, NULL, 'Production', 'ORGANIZATIONAL', NULL, NULL, false);
INSERT INTO public.guacamole_connection_group VALUES (2, NULL, 'Pool', 'BALANCING', NULL, NULL, false);


--
-- Data for Name: guacamole_connection; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_connection VALUES (1, 'Web 1', 1, 'ssh', 2, NULL, NULL, false, NULL, NULL, NULL);
INSERT INTO public.guacamole_connection VALUES (2, 'DB (primary)', 1, 'ssh', NULL, NULL, NULL, false, NULL, NULL, NULL);
INSERT INTO public.guacamole_connection VALUES (3, 'Win desktop', NULL, 'rdp', NULL, NULL, NULL, false, NULL, NULL, NULL);
INSERT INTO public.guacamole_connection VALUES (4, 'Café Mac', NULL, 'vnc', NULL, NULL, NULL, false, NULL, NULL, NULL);
INSERT INTO public.guacamole_connection VALUES (5, 'Router', NULL, 'telnet', NULL, NULL, NULL, false, NULL, NULL, NULL);
INSERT INTO public.guacamole_connection VALUES (6, 'Kiosk', NULL, 'rdp', NULL, NULL, NULL, false, NULL, NULL, NULL);
INSERT INTO public.guacamole_connection VALUES (7, 'Pool member', 2, 'ssh', NULL, NULL, NULL, false, NULL, NULL, NULL);


--
-- Data for Name: guacamole_connection_attribute; Type: TABLE DATA; Schema: public; Owner: salsa
--



--
-- Data for Name: guacamole_connection_group_attribute; Type: TABLE DATA; Schema: public; Owner: salsa
--



--
-- Data for Name: guacamole_entity; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_entity VALUES (1, 'guacadmin', 'USER');
INSERT INTO public.guacamole_entity VALUES (2, 'alice', 'USER');
INSERT INTO public.guacamole_entity VALUES (3, 'bob', 'USER');
INSERT INTO public.guacamole_entity VALUES (4, 'carol@example.com', 'USER');
INSERT INTO public.guacamole_entity VALUES (5, 'dave', 'USER');
INSERT INTO public.guacamole_entity VALUES (6, 'erin', 'USER');
INSERT INTO public.guacamole_entity VALUES (7, 'Ops', 'USER_GROUP');
INSERT INTO public.guacamole_entity VALUES (8, 'Developers', 'USER_GROUP');
INSERT INTO public.guacamole_entity VALUES (9, 'Engineering', 'USER_GROUP');
INSERT INTO public.guacamole_entity VALUES (10, 'Retired', 'USER_GROUP');


--
-- Data for Name: guacamole_connection_group_permission; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_connection_group_permission VALUES (2, 2, 'READ');


--
-- Data for Name: guacamole_sharing_profile; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_sharing_profile VALUES (1, 'Watch', 3);


--
-- Data for Name: guacamole_user; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_user VALUES (1, 1, '\xca458a7d494e3be824f5e1e175a1556c0f8eef2c2d7df3633bec4a29c4411960', '\xfe24adc5e11e2b25288d1704abe67a79e342ecc26064ce69c5b3177795a82264', '2026-12-07 02:09:52.386056-06', false, false, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
INSERT INTO public.guacamole_user VALUES (2, 2, '\x00112233', '\xaabb', '2026-12-07 02:09:52.387459-06', false, false, NULL, NULL, NULL, NULL, NULL, 'Alice', 'Alice@Example.com', NULL, NULL);
INSERT INTO public.guacamole_user VALUES (3, 3, '\x00112233', '\xaabb', '2026-12-07 02:09:52.387459-06', false, false, NULL, NULL, NULL, NULL, NULL, 'Bob', NULL, NULL, NULL);
INSERT INTO public.guacamole_user VALUES (4, 4, '\x00112233', '\xaabb', '2026-12-07 02:09:52.387459-06', false, false, NULL, NULL, NULL, NULL, NULL, 'Carol@Example.com', NULL, NULL, NULL);
INSERT INTO public.guacamole_user VALUES (5, 5, '\x00112233', '\xaabb', '2026-12-07 02:09:52.387459-06', true, false, NULL, NULL, NULL, NULL, NULL, 'Dave', NULL, NULL, NULL);
INSERT INTO public.guacamole_user VALUES (6, 6, '\x00112233', '\xaabb', '2026-12-07 02:09:52.387459-06', false, false, NULL, NULL, NULL, '2027-01-31', NULL, 'Erin', NULL, NULL, NULL);


--
-- Data for Name: guacamole_connection_history; Type: TABLE DATA; Schema: public; Owner: salsa
--



--
-- Data for Name: guacamole_connection_parameter; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_connection_parameter VALUES (1, 'recording-path', '${HISTORY_PATH}/${HISTORY_UUID}');
INSERT INTO public.guacamole_connection_parameter VALUES (1, 'sftp-disable-upload', 'true');
INSERT INTO public.guacamole_connection_parameter VALUES (1, 'enable-sftp', 'true');
INSERT INTO public.guacamole_connection_parameter VALUES (1, 'font-size', '12');
INSERT INTO public.guacamole_connection_parameter VALUES (1, 'color-scheme', 'green-black');
INSERT INTO public.guacamole_connection_parameter VALUES (1, 'host-key', 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEaeeM/ilTcbn/RLr9b16yN9PvSW/DW3C0w0m7aBxJS/');
INSERT INTO public.guacamole_connection_parameter VALUES (1, 'username', 'deploy');
INSERT INTO public.guacamole_connection_parameter VALUES (1, 'port', '22');
INSERT INTO public.guacamole_connection_parameter VALUES (1, 'hostname', 'web1.internal');
INSERT INTO public.guacamole_connection_parameter VALUES (2, 'password', 'it''s "a" \back\slash');
INSERT INTO public.guacamole_connection_parameter VALUES (2, 'username', 'postgres');
INSERT INTO public.guacamole_connection_parameter VALUES (2, 'hostname', '10.0.0.5');
INSERT INTO public.guacamole_connection_parameter VALUES (3, 'disable-audio', 'true');
INSERT INTO public.guacamole_connection_parameter VALUES (3, 'enable-wallpaper', 'true');
INSERT INTO public.guacamole_connection_parameter VALUES (3, 'disable-paste', 'true');
INSERT INTO public.guacamole_connection_parameter VALUES (3, 'cert-fingerprints', 'sha256:27091f7b53350caae222ce7d71628b33ba94d89c427852cc4d0ae7475c1c0f76');
INSERT INTO public.guacamole_connection_parameter VALUES (3, 'security', 'nla');
INSERT INTO public.guacamole_connection_parameter VALUES (3, 'password', 'P@ss	word!');
INSERT INTO public.guacamole_connection_parameter VALUES (3, 'domain', 'CORP');
INSERT INTO public.guacamole_connection_parameter VALUES (3, 'username', 'Administrator');
INSERT INTO public.guacamole_connection_parameter VALUES (3, 'port', '3389');
INSERT INTO public.guacamole_connection_parameter VALUES (3, 'hostname', 'win.internal');
INSERT INTO public.guacamole_connection_parameter VALUES (4, 'color-depth', '24');
INSERT INTO public.guacamole_connection_parameter VALUES (4, 'disable-copy', 'true');
INSERT INTO public.guacamole_connection_parameter VALUES (4, 'password', 'vncpass');
INSERT INTO public.guacamole_connection_parameter VALUES (4, 'port', '5900');
INSERT INTO public.guacamole_connection_parameter VALUES (4, 'hostname', 'mac.internal');
INSERT INTO public.guacamole_connection_parameter VALUES (5, 'port', '23');
INSERT INTO public.guacamole_connection_parameter VALUES (5, 'hostname', 'router.internal');
INSERT INTO public.guacamole_connection_parameter VALUES (6, 'ignore-cert', 'true');
INSERT INTO public.guacamole_connection_parameter VALUES (6, 'hostname', 'kiosk.internal');
INSERT INTO public.guacamole_connection_parameter VALUES (7, 'username', 'ops');
INSERT INTO public.guacamole_connection_parameter VALUES (7, 'hostname', 'pool1.internal');


--
-- Data for Name: guacamole_connection_permission; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_connection_permission VALUES (2, 1, 'UPDATE');
INSERT INTO public.guacamole_connection_permission VALUES (3, 4, 'READ');
INSERT INTO public.guacamole_connection_permission VALUES (4, 3, 'READ');
INSERT INTO public.guacamole_connection_permission VALUES (5, 1, 'READ');
INSERT INTO public.guacamole_connection_permission VALUES (6, 1, 'READ');
INSERT INTO public.guacamole_connection_permission VALUES (7, 2, 'READ');
INSERT INTO public.guacamole_connection_permission VALUES (7, 1, 'READ');
INSERT INTO public.guacamole_connection_permission VALUES (9, 6, 'READ');
INSERT INTO public.guacamole_connection_permission VALUES (9, 5, 'READ');
INSERT INTO public.guacamole_connection_permission VALUES (9, 4, 'READ');
INSERT INTO public.guacamole_connection_permission VALUES (10, 3, 'READ');


--
-- Data for Name: guacamole_sharing_profile_attribute; Type: TABLE DATA; Schema: public; Owner: salsa
--



--
-- Data for Name: guacamole_sharing_profile_parameter; Type: TABLE DATA; Schema: public; Owner: salsa
--



--
-- Data for Name: guacamole_sharing_profile_permission; Type: TABLE DATA; Schema: public; Owner: salsa
--



--
-- Data for Name: guacamole_system_permission; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_system_permission VALUES (1, 'CREATE_CONNECTION');
INSERT INTO public.guacamole_system_permission VALUES (1, 'CREATE_CONNECTION_GROUP');
INSERT INTO public.guacamole_system_permission VALUES (1, 'CREATE_SHARING_PROFILE');
INSERT INTO public.guacamole_system_permission VALUES (1, 'CREATE_USER');
INSERT INTO public.guacamole_system_permission VALUES (1, 'CREATE_USER_GROUP');
INSERT INTO public.guacamole_system_permission VALUES (1, 'ADMINISTER');
INSERT INTO public.guacamole_system_permission VALUES (4, 'AUDIT');


--
-- Data for Name: guacamole_user_attribute; Type: TABLE DATA; Schema: public; Owner: salsa
--



--
-- Data for Name: guacamole_user_group; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_user_group VALUES (1, 8, false);
INSERT INTO public.guacamole_user_group VALUES (2, 9, false);
INSERT INTO public.guacamole_user_group VALUES (3, 7, false);
INSERT INTO public.guacamole_user_group VALUES (4, 10, true);


--
-- Data for Name: guacamole_user_group_attribute; Type: TABLE DATA; Schema: public; Owner: salsa
--



--
-- Data for Name: guacamole_user_group_member; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_user_group_member VALUES (3, 2);
INSERT INTO public.guacamole_user_group_member VALUES (1, 3);
INSERT INTO public.guacamole_user_group_member VALUES (1, 6);
INSERT INTO public.guacamole_user_group_member VALUES (2, 8);
INSERT INTO public.guacamole_user_group_member VALUES (4, 2);


--
-- Data for Name: guacamole_user_group_permission; Type: TABLE DATA; Schema: public; Owner: salsa
--



--
-- Data for Name: guacamole_user_history; Type: TABLE DATA; Schema: public; Owner: salsa
--



--
-- Data for Name: guacamole_user_password_history; Type: TABLE DATA; Schema: public; Owner: salsa
--



--
-- Data for Name: guacamole_user_permission; Type: TABLE DATA; Schema: public; Owner: salsa
--

INSERT INTO public.guacamole_user_permission VALUES (1, 1, 'READ');
INSERT INTO public.guacamole_user_permission VALUES (1, 1, 'UPDATE');
INSERT INTO public.guacamole_user_permission VALUES (1, 1, 'ADMINISTER');


--
-- Name: guacamole_connection_connection_id_seq; Type: SEQUENCE SET; Schema: public; Owner: salsa
--

SELECT pg_catalog.setval('public.guacamole_connection_connection_id_seq', 7, true);


--
-- Name: guacamole_connection_group_connection_group_id_seq; Type: SEQUENCE SET; Schema: public; Owner: salsa
--

SELECT pg_catalog.setval('public.guacamole_connection_group_connection_group_id_seq', 2, true);


--
-- Name: guacamole_connection_history_history_id_seq; Type: SEQUENCE SET; Schema: public; Owner: salsa
--

SELECT pg_catalog.setval('public.guacamole_connection_history_history_id_seq', 1, false);


--
-- Name: guacamole_entity_entity_id_seq; Type: SEQUENCE SET; Schema: public; Owner: salsa
--

SELECT pg_catalog.setval('public.guacamole_entity_entity_id_seq', 10, true);


--
-- Name: guacamole_sharing_profile_sharing_profile_id_seq; Type: SEQUENCE SET; Schema: public; Owner: salsa
--

SELECT pg_catalog.setval('public.guacamole_sharing_profile_sharing_profile_id_seq', 1, true);


--
-- Name: guacamole_user_group_user_group_id_seq; Type: SEQUENCE SET; Schema: public; Owner: salsa
--

SELECT pg_catalog.setval('public.guacamole_user_group_user_group_id_seq', 4, true);


--
-- Name: guacamole_user_history_history_id_seq; Type: SEQUENCE SET; Schema: public; Owner: salsa
--

SELECT pg_catalog.setval('public.guacamole_user_history_history_id_seq', 1, false);


--
-- Name: guacamole_user_password_history_password_history_id_seq; Type: SEQUENCE SET; Schema: public; Owner: salsa
--

SELECT pg_catalog.setval('public.guacamole_user_password_history_password_history_id_seq', 1, false);


--
-- Name: guacamole_user_user_id_seq; Type: SEQUENCE SET; Schema: public; Owner: salsa
--

SELECT pg_catalog.setval('public.guacamole_user_user_id_seq', 6, true);


--
-- PostgreSQL database dump complete
--

\unrestrict ahN9W2U0yG3XYiWdQA57DbMvTUNhQ5CkuarwRYWfFmkDBW6TDZcjZtCbbfs3S9f

