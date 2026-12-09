// The master key seam of the vault: something that can wrap (encrypt) and
// unwrap (decrypt) the small per-secret data keys.
//
// Envelope encryption in one paragraph: every stored provider key is
// encrypted with its own random 256-bit "data key", and only that data key
// is encrypted ("wrapped") with the master key. The master key never touches
// the secrets themselves, so it can later live in a hardware-backed service
// (AWS KMS) that only ever sees 32-byte data keys, and rotating it means
// re-wrapping data keys, not re-encrypting every secret.
//
// Today the master key comes from the AI_KEYS_MASTER_KEY environment variable
// (LocalMasterKeyWrapper). To move to AWS KMS, write a KmsKeyWrapper that
// calls KMS Encrypt / Decrypt (or GenerateDataKey) and provide it instead:
// nothing else in the vault changes.
import { createCipheriv, createDecipheriv, createHash, randomBytes } from 'node:crypto'

/** A data key encrypted by the master key, plus which master key did it. */
export type WrappedDataKey = {
  /** Opaque bytes; only the wrapper that produced them can read them. */
  wrapped: Buffer
  /** Identifies the master key used, so the right one is picked to unwrap. */
  keyVersion: string
}

export interface KeyWrapper {
  /** Version id written next to every new secret (see WrappedDataKey). */
  readonly currentKeyVersion: string
  wrapDataKey(dataKey: Buffer): Promise<WrappedDataKey>
  /** Throws when the version is unknown or the wrapped bytes were altered. */
  unwrapDataKey(wrapped: WrappedDataKey): Promise<Buffer>
}

/** Thrown when AI_KEYS_MASTER_KEY is not exactly 32 bytes of base64. */
export class InvalidMasterKeyError extends Error {
  constructor() {
    // Never include the value: it is the secret.
    super('AI_KEYS_MASTER_KEY must be 32 random bytes encoded in base64 (44 characters).')
    this.name = 'InvalidMasterKeyError'
  }
}

/** Thrown when a secret was stored under a master key this server does not have. */
export class UnknownKeyVersionError extends Error {
  constructor(keyVersion: string) {
    super(`No master key with version "${keyVersion}" is configured on this server.`)
    this.name = 'UnknownKeyVersionError'
  }
}

/** AES-256-GCM: 12-byte nonce (the size GCM is designed for), 16-byte tag. */
const IV_BYTES = 12
const AUTH_TAG_BYTES = 16
const MASTER_KEY_BYTES = 32

/** Parses the base64 master key, refusing anything that is not 32 bytes. */
export function parseMasterKey(base64: string): Buffer {
  const trimmed = base64.trim()
  // Buffer.from silently skips invalid characters, so check the alphabet first.
  if (!/^[A-Za-z0-9+/]+={0,2}$/.test(trimmed)) throw new InvalidMasterKeyError()
  const key = Buffer.from(trimmed, 'base64')
  if (key.length !== MASTER_KEY_BYTES) throw new InvalidMasterKeyError()
  return key
}

/**
 * Version id of a local master key: "local-" + the first 16 hex characters
 * of its SHA-256. It changes whenever the key changes, so a secret stored
 * under an old key fails with a clear UnknownKeyVersionError instead of a
 * confusing decryption error, and it reveals nothing usable about the key.
 */
export function localKeyVersion(masterKey: Buffer): string {
  return `local-${createHash('sha256').update(masterKey).digest('hex').slice(0, 16)}`
}

/**
 * Wraps data keys with AES-256-GCM under the master key from the
 * environment. Wrapped layout: iv (12 bytes) | auth tag (16) | ciphertext.
 */
export class LocalMasterKeyWrapper implements KeyWrapper {
  readonly currentKeyVersion: string
  private readonly masterKey: Buffer

  constructor(masterKey: Buffer) {
    if (masterKey.length !== MASTER_KEY_BYTES) throw new InvalidMasterKeyError()
    // Own copy, so the caller can wipe its buffer.
    this.masterKey = Buffer.from(masterKey)
    this.currentKeyVersion = localKeyVersion(this.masterKey)
  }

  async wrapDataKey(dataKey: Buffer): Promise<WrappedDataKey> {
    const iv = randomBytes(IV_BYTES)
    const cipher = createCipheriv('aes-256-gcm', this.masterKey, iv)
    // The version is authenticated too: the wrapped key cannot be relabelled.
    cipher.setAAD(Buffer.from(this.currentKeyVersion, 'utf8'))
    const ciphertext = Buffer.concat([cipher.update(dataKey), cipher.final()])
    return {
      wrapped: Buffer.concat([iv, cipher.getAuthTag(), ciphertext]),
      keyVersion: this.currentKeyVersion,
    }
  }

  async unwrapDataKey({ wrapped, keyVersion }: WrappedDataKey): Promise<Buffer> {
    if (keyVersion !== this.currentKeyVersion) throw new UnknownKeyVersionError(keyVersion)
    const iv = wrapped.subarray(0, IV_BYTES)
    const authTag = wrapped.subarray(IV_BYTES, IV_BYTES + AUTH_TAG_BYTES)
    const ciphertext = wrapped.subarray(IV_BYTES + AUTH_TAG_BYTES)
    const decipher = createDecipheriv('aes-256-gcm', this.masterKey, iv, {
      authTagLength: AUTH_TAG_BYTES,
    })
    decipher.setAAD(Buffer.from(keyVersion, 'utf8'))
    decipher.setAuthTag(authTag)
    // final() throws if a single bit of iv, tag, ciphertext or version changed.
    return Buffer.concat([decipher.update(ciphertext), decipher.final()])
  }
}
