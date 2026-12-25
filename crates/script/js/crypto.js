// `crypto`. The arithmetic is done by `rf_net::crypto`; here are the keys, their formats and the rules of the API.
(function ($, window) {
  'use strict';
  const DOMException = $.use('DOMException');
  const own = {};
  const only = (key) => { if (key !== own) throw new TypeError('Illegal constructor'); };
  const err = (name, msg) => new DOMException(msg, name);
  const unsupported = (what) => err('NotSupportedError', `${what} is not supported.`);
  const bytesOf = (b) => {
    if (ArrayBuffer.isView(b)) return new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
    if (b instanceof ArrayBuffer) return new Uint8Array(b);
    throw new TypeError('The provided value is not of type \'(ArrayBuffer or ArrayBufferView)\'.');
  };
  const join = (...parts) => {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of parts) { out.set(p, at); at += p.length; }
    return out;
  };
  const same = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);
  /** Bytes from the engine, or an error when it gives none. */
  const done = (b, name = 'OperationError', msg = 'The operation failed.') => { if (b === null) throw err(name, msg); return b; };
  const sha = (name, data) => $.crypt('sha', name, data);

  // --- Algorithms ---
  const NAMES = ['SHA-1', 'SHA-256', 'SHA-384', 'SHA-512', 'AES-GCM', 'HMAC', 'HKDF', 'PBKDF2', 'ECDSA', 'RSASSA-PKCS1-v1_5', 'RSA-PSS', 'RSA-OAEP'];
  const SIZES = { 'P-256': 32, 'P-384': 48 };
  const algorithm = (a) => {
    const o = typeof a === 'object' && a !== null ? a : { name: a };
    if (o.name === undefined) throw new TypeError("Algorithm: name: Missing or not a string");
    const name = NAMES.find((n) => n.toLowerCase() === `${o.name}`.toLowerCase());
    if (!name) throw err('NotSupportedError', `Algorithm: Unrecognized name`);
    return { ...o, name };
  };
  const hashOf = (a) => {
    if (a.hash === undefined) throw new TypeError('Algorithm: hash: Missing required property');
    const { name } = algorithm(a.hash);
    if (!name.startsWith('SHA')) throw unsupported(name);
    return name;
  };
  const curveOf = (a) => {
    if (!Object.hasOwn(SIZES, a.namedCurve)) throw unsupported(`The curve ${a.namedCurve}`);
    return a.namedCurve;
  };
  const isRSA = (name) => name.startsWith('RSA');
  /** What a key of a kind may be used for. */
  const allowed = (name, type) => {
    const wrap = ['encrypt', 'decrypt', 'wrapKey', 'unwrapKey'];
    if (name === 'AES-GCM') return wrap;
    if (name === 'HMAC') return ['sign', 'verify'];
    if (name === 'HKDF' || name === 'PBKDF2') return ['deriveKey', 'deriveBits'];
    if (name === 'RSA-OAEP') return type === 'public' ? ['encrypt', 'wrapKey'] : ['decrypt', 'unwrapKey'];
    return type === 'public' ? ['verify'] : ['sign'];
  };

  // --- Keys ---
  /** Type, algorithm and uses of a key, and its bytes: `data` is secret (PKCS #8 for a pair), `open` is public. */
  const inner = new WeakMap();
  class CryptoKey {
    constructor(key, k) { only(key); inner.set(this, k); }
    get type() { return of(this).type; }
    get extractable() { return of(this).extractable; }
    get algorithm() { return of(this).algorithm; }
    get usages() { return of(this).usages; }
  }
  const of = (key) => {
    const k = key && typeof key === 'object' ? inner.get(key) : undefined;
    if (!k) throw new TypeError("The provided value is not of type 'CryptoKey'.");
    return k;
  };
  const ALL = ['encrypt', 'decrypt', 'sign', 'verify', 'deriveKey', 'deriveBits', 'wrapKey', 'unwrapKey'];
  const uses = (list) => {
    const asked = [...list].map(String);
    if (asked.some((u) => !ALL.includes(u))) throw new TypeError(`The provided value is not a valid enum value of type KeyUsage.`);
    return ALL.filter((u) => asked.includes(u));
  };
  const make = (type, algorithm, extractable, usages, bytes) => {
    const may = allowed(algorithm.name, type);
    if (usages.some((u) => !may.includes(u))) throw err('SyntaxError', 'Cannot create a key using the specified key usages.');
    if (type !== 'public' && !usages.length) throw err('SyntaxError', 'Usages cannot be empty when creating a key.');
    return new CryptoKey(own, { type, algorithm, extractable: !!extractable, usages, ...bytes });
  };
  /** Checks that a key may serve an operation and gives its insides. */
  const use = (key, alg, usage) => {
    const k = of(key);
    if (alg && k.algorithm.name !== alg.name) throw err('InvalidAccessError', 'key.algorithm does not match that of operation');
    if (!k.usages.includes(usage)) throw err('InvalidAccessError', `key.usages does not permit this operation`);
    return k;
  };
  // A key travels to another page and to a database as text.
  const keyData = (key) => JSON.stringify(of(key), (_, v) => v instanceof Uint8Array ? { bytes: v.toBase64() } : v);
  const keyOf = (text) => new CryptoKey(own, JSON.parse(text, (_, v) => v && typeof v.bytes === 'string' ? Uint8Array.fromBase64(v.bytes) : v));

  // --- Formats ---
  const b64 = (b) => b.toBase64({ alphabet: 'base64url', omitPadding: true });
  const unb64 = (s) => {
    try { return Uint8Array.fromBase64(s, { alphabet: 'base64url' }); } catch { throw err('DataError', 'The JWK member could not be base64url decoded.'); }
  };
  const hex = (s) => Uint8Array.fromHex(s);
  const der = (tag, ...parts) => {
    const body = join(...parts), n = body.length;
    return join(n < 128 ? [tag, n] : n < 256 ? [tag, 129, n] : [tag, 130, n >> 8, n & 255], body);
  };
  /** The elements inside a piece of DER: pairs of a tag and its content. */
  const parts = (b) => {
    const out = [];
    for (let at = 0; at < b.length;) {
      const tag = b[at++];
      let n = b[at++];
      if (n > 127) { let k = n & 127; for (n = 0; k--;) n = n * 256 + b[at++]; }
      if (!(at + n <= b.length)) throw err('DataError', 'The key is damaged.');
      out.push([tag, b.slice(at, at += n)]);
    }
    return out;
  };
  const EC = hex('06072a8648ce3d0201'), RSA = hex('06092a864886f70d0101010500');
  const CURVES = { 'P-256': hex('06082a8648ce3d030107'), 'P-384': hex('06052b81040022') };
  const ecKind = (curve) => der(0x30, EC, CURVES[curve]);
  const int = (b) => der(2, b[0] > 127 ? [0] : [], b);
  const unint = (b) => { let i = 0; while (i < b.length - 1 && !b[i]) i++; return b.slice(i); };
  const ecPrivate = (curve, d, open) => der(0x30, [2, 1, 0], ecKind(curve), der(4, der(0x30, [2, 1, 1], der(4, d), der(0xa1, der(3, [0], open)))));
  /** The secret number and the public point from PKCS #8. */
  const ecParts = (pkcs8) => {
    const key = parts(parts(parts(pkcs8)[0][1])[2][1])[0][1], [, d, ...more] = parts(key), open = more.find((p) => p[0] === 0xa1);
    if (!open) throw unsupported('A private key without the public one');
    return { d: d[1], open: parts(open[1])[0][1].slice(1) };
  };
  const rsaAlgorithm = (name, hash, n, e) => ({ name, modulusLength: n.length * 8 - Math.clz32(n[0]) + 24, publicExponent: e, hash: { name: hash } });
  const jwkName = { 'RSASSA-PKCS1-v1_5': 'RS', 'RSA-PSS': 'PS', HMAC: 'HS' };
  const jwkAlg = ({ name, hash, length }) => {
    if (name === 'AES-GCM') return `A${length}GCM`;
    const n = hash.name.slice(4);
    return name === 'RSA-OAEP' ? n === '1' ? 'RSA-OAEP' : `RSA-OAEP-${n}` : jwkName[name] + n;
  };

  const importKey = (format, data, alg, extractable, list) => {
    const a = algorithm(alg), usages = uses(list), { name } = a;
    const wrong = () => unsupported(`Importing a ${name} key as ${format}`);
    if (format === 'jwk') {
      if (typeof data !== 'object' || data === null || ArrayBuffer.isView(data) || data instanceof ArrayBuffer) throw new TypeError('Key data must be an object for JWK import');
      const need = isRSA(name) ? 'RSA' : name === 'ECDSA' ? 'EC' : 'oct';
      if (data.kty !== need) throw err('DataError', `The JWK "kty" member was not "${need}"`);
      if (data.ext === false && extractable) throw err('DataError', 'The JWK "ext" member was inconsistent with that specified by the Web Crypto call');
      if (data.key_ops && usages.some((u) => !data.key_ops.includes(u))) throw err('DataError', 'The JWK "key_ops" member was inconsistent with that specified by the Web Crypto call. The JWK usage must be a superset of those requested');
    } else if (['raw', 'spki', 'pkcs8'].includes(format)) data = bytesOf(data).slice(); else throw new TypeError(`The provided value '${format}' is not a valid enum value of type KeyFormat.`);

    if (isRSA(name)) {
      const hash = hashOf(a);
      let n, e, secret;
      if (format === 'jwk') {
        if (data.d !== undefined) throw unsupported('A private RSA key as jwk');
        [n, e] = [unb64(data.n), unb64(data.e)];
      } else if (format === 'spki') {
        const [, bits] = parts(parts(data)[0][1]);
        [n, e] = parts(parts(bits[1].slice(1))[0][1]).map((p) => unint(p[1]));
      } else if (format === 'pkcs8') {
        secret = data;
        [, n, e] = parts(parts(parts(parts(data)[0][1])[2][1])[0][1]).map((p) => unint(p[1]));
      } else throw wrong();
      return make(secret ? 'private' : 'public', rsaAlgorithm(name, hash, n, e), extractable, usages, { n, e, data: secret });
    }
    if (name === 'ECDSA') {
      const namedCurve = curveOf(a), size = SIZES[namedCurve];
      let open = data, d;
      if (format === 'jwk') {
        if (data.crv !== namedCurve) throw err('DataError', 'The JWK "crv" member does not match the algorithm.');
        [open, d] = [join([4], unb64(data.x), unb64(data.y)), data.d && unb64(data.d)];
      } else if (format === 'spki') {
        const [kind, bits] = parts(parts(data)[0][1]);
        if (!same(der(0x30, kind[1]), ecKind(namedCurve))) throw err('DataError', 'The key is on another curve.');
        open = bits[1].slice(1);
      } else if (format === 'pkcs8') ({ d, open } = ecParts(data));
      if (open.length !== 2 * size + 1 || open[0] !== 4 || d && d.length !== size) throw err('DataError', 'The key has a wrong length.');
      return make(d ? 'private' : 'public', { name, namedCurve }, extractable, usages, { open, data: d && ecPrivate(namedCurve, d, open) });
    }
    if (format === 'jwk') data = unb64(data.k); else if (format !== 'raw') throw wrong();
    if (name === 'AES-GCM') return make('secret', { name, length: aesLength(data.length * 8, 'DataError') }, extractable, usages, { data });
    if (name === 'HMAC') {
      if (!data.length) throw err('DataError', 'HMAC key data must not be empty');
      return make('secret', { name, hash: { name: hashOf(a) }, length: a.length ?? data.length * 8 }, extractable, usages, { data });
    }
    if (name !== 'HKDF' && name !== 'PBKDF2') throw unsupported(name);
    if (extractable) throw err('SyntaxError', 'KDF keys must set extractable=false');
    return make('secret', { name }, false, usages, { data });
  };
  const aesLength = (n, wrong = 'OperationError') => {
    if (n === 192) throw unsupported('A 192-bit AES key');
    if (n !== 128 && n !== 256) throw err(wrong, 'AES key data must be 128 or 256 bits');
    return n;
  };

  const exportKey = (format, key) => {
    const { type, algorithm, extractable, usages, data, open, n, e } = of(key), { name } = algorithm;
    if (!extractable && type !== 'public') throw err('InvalidAccessError', 'key is not extractable');
    const wrong = () => err(type === 'secret' ? 'NotSupportedError' : 'InvalidAccessError', `The key can't be exported as ${format}.`);
    if (format === 'jwk') {
      const all = { key_ops: [...usages], ext: extractable };
      if (type === 'secret') return { kty: 'oct', k: b64(data), alg: jwkAlg(algorithm), ...all };
      if (name === 'ECDSA') {
        const size = SIZES[algorithm.namedCurve];
        return { kty: 'EC', crv: algorithm.namedCurve, x: b64(open.slice(1, size + 1)), y: b64(open.slice(size + 1)), ...type === 'private' && { d: b64(ecParts(data).d) }, ...all };
      }
      if (type === 'private') throw unsupported('A private RSA key as jwk');
      return { kty: 'RSA', n: b64(n), e: b64(e), alg: jwkAlg(algorithm), ...all };
    }
    let out;
    if (format === 'raw' && (type === 'secret' || type === 'public' && open)) out = (data ?? open).slice();
    if (format === 'pkcs8' && type === 'private') out = data.slice();
    if (format === 'spki' && type === 'public') out = open ? der(0x30, ecKind(algorithm.namedCurve), der(3, [0], open)) : der(0x30, der(0x30, RSA), der(3, [0], der(0x30, int(n), int(e))));
    if (!out) throw wrong();
    return out.buffer;
  };

  const generateKey = (alg, extractable, list) => {
    const a = algorithm(alg), usages = uses(list), { name } = a;
    if (name === 'ECDSA') {
      const namedCurve = curveOf(a), data = done($.crypt('ecNew', namedCurve)), { open } = ecParts(data), kind = { name, namedCurve };
      const privateKey = make('private', kind, extractable, usages.filter((u) => u !== 'verify'), { data, open });
      return { publicKey: make('public', kind, true, usages.filter((u) => u !== 'sign'), { open }), privateKey };
    }
    if (name === 'AES-GCM') return make('secret', { name, length: aesLength(a.length) }, extractable, usages, { data: $.random(a.length / 8) });
    if (name !== 'HMAC') throw unsupported(`Generating a ${name} key`);
    const hash = hashOf(a), length = a.length ?? (hash === 'SHA-1' || hash === 'SHA-256' ? 512 : 1024);
    if (!length) throw err('OperationError', 'HMAC key length must not be zero');
    return make('secret', { name, hash: { name: hash }, length }, extractable, usages, { data: $.random(Math.ceil(length / 8)) });
  };

  // --- Operations ---
  /** What takes long is done away from the page. `null` stands for a failure, as in `$.crypt`. */
  const later = (...args) => new Promise((ok) => $.later(...args, ok));
  /** The name of the padding and hash of an RSA signature. The library only knows salts as long as the hash. */
  const rsaPad = (a, k) => {
    const hash = k.algorithm.hash.name;
    if (a.name !== 'RSA-PSS') return `PKCS1 ${hash}`;
    if (a.saltLength !== sha(hash, new Uint8Array()).length) throw unsupported('This length of the salt');
    return `PSS ${hash}`;
  };
  const ecHash = (a, k) => {
    const { namedCurve } = k.algorithm;
    if (hashOf(a) !== (namedCurve === 'P-256' ? 'SHA-256' : 'SHA-384')) throw unsupported(`${namedCurve} with ${hashOf(a)}`);
    return namedCurve;
  };
  const sign = (alg, key, data) => {
    const a = algorithm(alg), k = use(key, a, 'sign'), d = bytesOf(data);
    if (a.name === 'HMAC') return $.crypt('hmac', k.algorithm.hash.name, k.data, d);
    return a.name === 'ECDSA' ? $.crypt('ecSign', ecHash(a, k), k.data, d) : later('rsaSign', rsaPad(a, k), k.data, d, 0, 0);
  };
  const verify = (alg, key, signature, data) => {
    const a = algorithm(alg), k = use(key, a, 'verify'), s = bytesOf(signature), d = bytesOf(data);
    if (a.name === 'HMAC') return $.crypt('hmacCheck', k.algorithm.hash.name, k.data, d, s);
    return a.name === 'ECDSA' ? $.crypt('ecCheck', ecHash(a, k), k.open, d, s) : $.crypt('rsaCheck', rsaPad(a, k), k.n, k.e, d, s);
  };
  const mask = (hash, seed, length) => {
    const out = [];
    for (let i = 0, n = 0; n < length; i++) { const h = sha(hash, join(seed, [i >> 24, i >> 16 & 255, i >> 8 & 255, i & 255])); out.push(h); n += h.length; }
    return join(...out).subarray(0, length);
  };
  const xor = (a, b) => a.map((x, i) => x ^ b[i]);
  /** Encryption for the owner of a public key (RSA-OAEP). Nothing secret but the message takes part in it. */
  const oaep = (a, k, data) => {
    const hash = k.algorithm.hash.name, label = sha(hash, a.label ? bytesOf(a.label) : new Uint8Array()), size = k.n.length, h = label.length;
    if (data.length > size - 2 * h - 2) throw err('OperationError', 'The data is too long for this key.');
    const seed = $.random(h), block = join(label, new Uint8Array(size - data.length - 2 * h - 2), [1], data);
    const hidden = xor(block, mask(hash, seed, block.length));
    const big = (b) => BigInt(`0x${b.toHex()}`), n = big(k.n);
    let base = big(join(xor(seed, mask(hash, hidden, h)), hidden)), e = big(k.e), out = 1n;
    for (; e; e >>= 1n, base = base * base % n) if (e & 1n) out = out * base % n;
    return hex(out.toString(16).padStart(2 * size, '0'));
  };
  const cipher = (alg, k, data, encrypt) => {
    if (alg.name === 'RSA-OAEP') { if (encrypt) return oaep(alg, k, data); throw unsupported('Decrypting with RSA'); }
    if (alg.name !== 'AES-GCM') throw unsupported(alg.name);
    const iv = bytesOf(alg.iv);
    if (iv.length !== 12 || (alg.tagLength ?? 128) !== 128) throw unsupported('AES-GCM with other lengths than 96 bits of iv and 128 bits of tag');
    return done($.crypt(encrypt ? 'seal' : 'unseal', '', k.data, iv, alg.additionalData ? bytesOf(alg.additionalData) : new Uint8Array(), data));
  };
  /** The most bits derived at once, and the most rounds in all: about half a minute. Fewer than `FEW` are done at once. */
  const MOST = 1 << 23, ROUNDS = 1e8, FEW = 2000;
  const derive = (a, k, length) => {
    if (length === null || length === undefined || length % 8) throw err('OperationError', 'The length has to be a multiple of 8 bits.');
    if (length < 0 || length > MOST) throw err('OperationError', 'The length is out of range.');
    const salt = bytesOf(a.salt), hash = hashOf(a);
    if (a.name === 'HKDF') return $.crypt('hkdf', hash, k.data, salt, bytesOf(a.info), length / 8);
    if (!(a.iterations >= 1)) throw err('OperationError', 'PBKDF2 requires at least one iteration');
    const rounds = a.iterations * Math.max(length / 160, 1);
    if (rounds > ROUNDS) throw err('OperationError', 'PBKDF2 would take too long.');
    if (rounds < FEW) return $.crypt('pbkdf2', hash, k.data, salt, a.iterations, length / 8);
    return later('pbkdf2', hash, k.data, salt, a.iterations, length / 8);
  };

  class SubtleCrypto {
    constructor(key) { only(key); }
    async digest(alg, data) {
      const { name } = algorithm(alg);
      if (!name.startsWith('SHA')) throw unsupported(name);
      return sha(name, bytesOf(data)).buffer;
    }
    async generateKey(alg, extractable, usages) { return generateKey(alg, extractable, usages); }
    async importKey(format, data, alg, extractable, usages) { return importKey(`${format}`, data, alg, extractable, usages); }
    async exportKey(format, key) { return exportKey(`${format}`, key); }
    async sign(alg, key, data) { return done(await sign(alg, key, data)).buffer; }
    async verify(alg, key, signature, data) { return verify(alg, key, signature, data); }
    async encrypt(alg, key, data) { const a = algorithm(alg); return cipher(a, use(key, a, 'encrypt'), bytesOf(data), true).buffer; }
    async decrypt(alg, key, data) { const a = algorithm(alg); return cipher(a, use(key, a, 'decrypt'), bytesOf(data), false).buffer; }
    async deriveBits(alg, key, length) { const a = algorithm(alg); return done(await derive(a, use(key, a, 'deriveBits'), length)).buffer; }
    async deriveKey(alg, key, kind, extractable, usages) {
      const a = algorithm(alg), k = use(key, a, 'deriveKey'), to = algorithm(kind);
      const length = to.name === 'AES-GCM' ? aesLength(to.length) : to.name === 'HMAC' ? to.length ?? (/1$|256/.test(hashOf(to)) ? 512 : 1024) : 256;
      return importKey('raw', done(await derive(a, k, length)), kind, extractable, usages);
    }
    async wrapKey(format, key, by, alg) {
      const a = algorithm(alg), k = use(by, a, 'wrapKey'), out = exportKey(`${format}`, key);
      return cipher(a, k, format === 'jwk' ? $.encode(JSON.stringify(out)) : new Uint8Array(out), true).buffer;
    }
    async unwrapKey(format, data, by, alg, kind, extractable, usages) {
      const a = algorithm(alg), out = cipher(a, use(by, a, 'unwrapKey'), bytesOf(data), false);
      return importKey(`${format}`, format === 'jwk' ? JSON.parse(new ($.use('TextDecoder'))().decode(out)) : out, kind, extractable, usages);
    }
  }
  class Crypto {
    constructor(key) { only(key); }
    get subtle() { return subtle; }
    getRandomValues(a) {
      if (!ArrayBuffer.isView(a) || a instanceof DataView || a instanceof Float32Array || a instanceof Float64Array) throw err('TypeMismatchError', "Failed to execute 'getRandomValues' on 'Crypto': The provided ArrayBufferView is of the wrong type.");
      if (a.byteLength > 65536) throw err('QuotaExceededError', `Failed to execute 'getRandomValues' on 'Crypto': The ArrayBufferView's byte length (${a.byteLength}) exceeds the number of bytes of entropy available via this API (65536).`);
      bytesOf(a).set($.random(a.byteLength));
      return a;
    }
    randomUUID() {
      return $.use('uuid')();
    }
  }
  if (!window.isSecureContext) { delete Crypto.prototype.subtle; delete Crypto.prototype.randomUUID; }
  const subtle = new SubtleCrypto(own);
  $.brand(CryptoKey, SubtleCrypto, Crypto);
  return { crypto: new Crypto(own), Crypto, SubtleCrypto, CryptoKey, keyData, keyOf };
})
