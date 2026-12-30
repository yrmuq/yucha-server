# Secure deployment

Use a private network for clients without STARTTLS support. The Syncplay password exchange by itself does not protect the session. Use a unique password for this service.

## Public server with STARTTLS

1. Save [docker-compose.yml](../docker-compose.yml), [docker-compose.tls.yml](../docker-compose.tls.yml) and [.env.example](../.env.example) in the same directory.
2. Copy the example to `.env` and restrict it to your account with `chmod 600 .env`. Replace the two placeholders with independent secrets. Run `openssl rand -hex 32` once for each. Store the salt with your backups to keep managed rooms accessible.
3. Put your DNS name's certificate in `tls/cert.pem`, its private key in `tls/privkey.pem` and the intermediate certificates in `tls/chain.pem`. Use a trusted certificate. Give the container user (UID `10001`) read access to these files and traversal access to the directory. Keep the key private. The [read-only bind mount](https://docs.docker.com/engine/storage/bind-mounts/) prevents container writes.
4. Start and update the service with both Compose files.

```sh
docker compose -f docker-compose.yml -f docker-compose.tls.yml pull
docker compose -f docker-compose.yml -f docker-compose.tls.yml up -d
docker compose -f docker-compose.yml -f docker-compose.tls.yml logs --tail 20
```

Connect to the certified DNS name on TCP port `8999` with a TLS-capable client. Confirm that the client reports an encrypted connection. Certificates reload automatically. A failed reload keeps the last working pair and reports `YS007`.

## Connection limits

Network quotas group IPv4 addresses individually and IPv6 addresses by /64. After five failed authentications the waiting period starts at two seconds and increases up to 128 seconds. Successful connections behind a shared router do not consume the controller authentication budget. For large trusted groups behind one address adjust `--max-per-ip` together with `--max-connections`.

Filter unused ports at the host firewall and ask your hosting provider for upstream protection against volumetric DDoS. Application limits cannot restore bandwidth consumed before traffic reaches the server. See [NIST's guidance on DDoS mitigation](https://nvlpubs.nist.gov/nistpubs/SpecialPublications/NIST.SP.800-189.pdf).

## Channel isolation

Stable builds read `YUCHA_*` environment variables (`YUCHA_PASSWORD`, `YUCHA_SALT`, etc.). Development builds read `YUCHA_DEV_*`. Supplying variables for another channel stops startup with `YS039`. Give development containers their own data volume and host port. Keep the stable Compose configuration on stable tags.
