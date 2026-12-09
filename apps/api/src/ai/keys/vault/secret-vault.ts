// Encrypts and decrypts users' AI provider keys (envelope encryption).
//
//   encrypt: new random data key -> AES-256-GCM(secret) with it -> wrap the
//            data key with the master key (KeyWrapper) -> forget the data key.
//   decrypt: unwrap the data key -> AES-256-GCM decrypt -> plaintext, used in
//            memory for one provider call and then dropped.
//
// "Associated data" (AAD) binds each ciphertext to the row it belongs to
// (key id, owner, provider): copying the encrypted bytes of one row into
// another makes decryption fail instead of handing someone else's key over.
//
// Nothing in here logs, and errors never contain plaintext or key material.
import { createCipheriv, createDecipheriv, randomBytes } from 'node:crypto'
import type { KeyWrapper } from './key-wrapper.js'

const IV_BYTES = 12
const AUTH_TAG_BYTES = 16
const DATA_KEY_BYTES = 32

/** Everything stored for one secret; all byte fields are opaque. */
export type EncryptedSecret = {
  ciphertext: Buffer
  iv: Buffer
  authTag: Buffer
  /** The data key, encrypted by the master key. */
  wrappedDataKey: Buffer
  /** Which master key wrapped the data key. */
  keyVersion: string
}

/** Thrown when a stored secret cannot be decrypted (altered, wrong row, wrong master key). */
export class SecretDecryptionError extends Error {
  constructor() {
    super('A stored secret could not be decrypted: it was altered or belongs to another record.')
    this.name = 'SecretDecryptionError'
  }
}

export class SecretVault {
  constructor(private readonly keyWrapper: KeyWrapper) {}

  /** Version of the master key new secrets are written with. */
  get currentKeyVersion(): string {
    return this.keyWrapper.currentKeyVersion
  }

  /**
   * Encrypts `plaintext`. `associatedData` is not secret but must be given
   * again, identical, to decrypt (see the header comment).
   */
  async encrypt(plaintext: string, associatedData: string): Promise<EncryptedSecret> {
    const dataKey = randomBytes(DATA_KEY_BYTES)
    try {
      const iv = randomBytes(IV_BYTES)
      const cipher = createCipheriv('aes-256-gcm', dataKey, iv)
      cipher.setAAD(Buffer.from(associatedData, 'utf8'))
      const ciphertext = Buffer.concat([cipher.update(plaintext, 'utf8'), cipher.final()])
      const { wrapped, keyVersion } = await this.keyWrapper.wrapDataKey(dataKey)
      return { ciphertext, iv, authTag: cipher.getAuthTag(), wrappedDataKey: wrapped, keyVersion }
    } finally {
      // Best effort: do not leave the data key lying in memory.
      dataKey.fill(0)
    }
  }

  /** Decrypts a secret; throws SecretDecryptionError on any mismatch. */
  async decrypt(secret: EncryptedSecret, associatedData: string): Promise<string> {
    let dataKey: Buffer | null = null
    try {
      dataKey = await this.keyWrapper.unwrapDataKey({
        wrapped: secret.wrappedDataKey,
        keyVersion: secret.keyVersion,
      })
      const decipher = createDecipheriv('aes-256-gcm', dataKey, secret.iv, {
        authTagLength: AUTH_TAG_BYTES,
      })
      decipher.setAAD(Buffer.from(associatedData, 'utf8'))
      decipher.setAuthTag(secret.authTag)
      return Buffer.concat([decipher.update(secret.ciphertext), decipher.final()]).toString('utf8')
    } catch (error) {
      // Keep a clear message for a missing master key; hide crypto details otherwise.
      if (error instanceof Error && error.name === 'UnknownKeyVersionError') throw error
      throw new SecretDecryptionError()
    } finally {
      dataKey?.fill(0)
    }
  }
}
