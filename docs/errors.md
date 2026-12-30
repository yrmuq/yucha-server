# Server errors

Code | Meaning / Cause
--- | ---
YS002 | The password or salt environment variable is not valid UTF-8.
YS003 | The operating system could not supply randomness for a temporary salt.
YS004 | The welcome file is unreadable or is not UTF-8.
YS005 | The welcome template exceeds 10,000 bytes.
YS006 | The TLS certificate, key or chain could not be loaded at startup.
YS007 | A certificate refresh failed. New connections still use the previous certificate.
YS008 | Client data could not be read from the socket.
YS009 | The client closed its connection.
YS010 | A JSON line exceeds 16,384 bytes.
YS011 | A client message is not valid UTF-8 JSON.
YS012 | A client did not accept a reply within five seconds.
YS013 | The socket could not send a reply.
YS014 | This server requires STARTTLS before login.
YS015 | The first application command must be Hello.
YS016 | The operating system could not accept a connection.
YS017 | SQLite could not save a room or version snapshot.
YS018 | The requested address or port could not be bound.
YS019 | The server could not open any requested listening socket.
YS020 | A required name or version is empty, missing or contains a control character.
YS021 | The server has reached 256 rooms.
YS022 | The room has reached 32 clients.
YS023 | The address reached an authentication limit. Allow the cooldown to expire.
YS024 | The server password is absent or does not match.
YS025 | State must contain an object.
YS026 | Room changes exceeded their rate limit.
YS027 | Readiness must be a boolean, zero, one or null.
YS028 | A playlist must be an array of strings.
YS029 | Client commands must be sent in a JSON object.
YS030 | The server has already removed this session.
YS031 | Commands exceeded the session budget.
YS032 | A chat message must be a string.
YS033 | Set must contain an object.
YS034 | A client sent an Error command.
YS035 | An unsupported command arrived after login.
YS036 | Room data, the permanent room list or statistics storage could not be opened or validated.
YS037 | SQLite could not finish writing during shutdown.
YS038 | Incoming lines or bytes exceeded the input budget, including empty lines.
YS039 | The supplied environment variables belong to another build channel. Use the channel's environment variables and a separate data volume.
YS040 | A configured password or salt is empty.
YS041 | A server configuration environment variable has an invalid or conflicting value.
