-- Run as a PostgreSQL superuser, then start the container again.
CREATE ROLE no50kyear_owner LOGIN BYPASSRLS PASSWORD '<password of no50kyear_owner>';
CREATE ROLE no50kyear_app LOGIN PASSWORD '<password of no50kyear_app>';
CREATE ROLE no50kyear_auth LOGIN PASSWORD '<password of no50kyear_auth>';
CREATE DATABASE no50kyear OWNER no50kyear_owner;
\connect no50kyear
CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE EXTENSION IF NOT EXISTS btree_gist;
REVOKE TEMPORARY ON DATABASE no50kyear FROM PUBLIC;
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
GRANT CONNECT ON DATABASE no50kyear TO no50kyear_app, no50kyear_auth;
