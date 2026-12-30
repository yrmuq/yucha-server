## Required Behavior

- Send attention alerts only between consenting clients in the same room and throttle both ends so a group cannot repeatedly interrupt one viewer.

## External Compatibility Constraints

- Syncplay negotiates STARTTLS on the same connection before Hello and expects the strings `true` and `false` in the reply.
- Keep the numeric Syncplay protocol version separate from the Yucha build version. Older clients compare the Hello fields to decide which commands they can send.
- Wait for the matching server counter before accepting playback reports after initial join, room switch, forced seek or pause. Otherwise stale positions can overwrite the active room state.
- Preserve the server salt across deployments. It determines managed room identifiers and losing it breaks existing controller access.
- File sizes can be privacy hashes. Preserve strings alongside numeric sizes and relay Yucha's optional YouTube title and height.
- Preserve `yuchaShare` alongside `yuchaNudge` in client feature lists so Yucha clients distinguish explicit share tokens from legacy playlist appends.
- Treat empty `Set.file` names (`""`) as cleared media (`{}`) while still broadcasting `"file": {}` so peers clear unloaded media and unloaded clients do not affect slowest-peer tracking.
- Accept `NULL` `position` in `persistent_rooms` for compatibility with official Syncplay databases.
