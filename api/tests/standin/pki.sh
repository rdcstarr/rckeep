#!/bin/sh
# Makes a throwaway CA and a certificate for localhost. The CA's key never leaves this container; the CA's certificate
# goes to /ca for the tests to trust, and the certificate with its key to /tls for the proxy.
set -eu

# Already made by an earlier start: the CA's key is gone, so a new certificate could not be signed for the same CA.
if [ -f /tls/leaf.pem ] && [ -f /ca/ca.pem ]; then
    exit 0
fi

cd /tmp

openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 7 \
    -subj "/CN=Rckeep test CA" -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign" \
    -keyout ca.key -out ca.pem

openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -subj "/CN=localhost" -keyout /tls/leaf.key -out leaf.csr

printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n' > leaf.ext
openssl x509 -req -in leaf.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 7 -extfile leaf.ext -out /tls/leaf.pem

rm -f ca.key ca.srl leaf.csr leaf.ext
chmod 644 /tls/leaf.pem /tls/leaf.key
cp ca.pem /ca/ca.pem
chmod 644 /ca/ca.pem
