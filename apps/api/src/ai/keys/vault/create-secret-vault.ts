// Builds the vault from AI_KEYS_MASTER_KEY, or null when it is missing or
// malformed. A null vault only switches off the "bring your own key"
// features (503 ai_keys_not_configured); the rest of the AI module and the
// gateway start normally.
import { Logger } from '@nestjs/common'
import type { AiConfig } from '../../../config/ai.config.js'
import { InvalidMasterKeyError, LocalMasterKeyWrapper, parseMasterKey } from './key-wrapper.js'
import { SecretVault } from './secret-vault.js'

/** Injection token of the vault (SecretVault | null). */
export const AI_KEY_VAULT = Symbol('AI_KEY_VAULT')

export function createSecretVault(
  config: Pick<AiConfig, 'keysMasterKey'>,
  logger = new Logger('AiKeyVault'),
): SecretVault | null {
  if (!config.keysMasterKey) {
    logger.warn('AI_KEYS_MASTER_KEY is not set: users cannot add their own AI provider keys.')
    return null
  }
  try {
    const masterKey = parseMasterKey(config.keysMasterKey)
    const vault = new SecretVault(new LocalMasterKeyWrapper(masterKey))
    masterKey.fill(0)
    return vault
  } catch (error) {
    if (error instanceof InvalidMasterKeyError) {
      // The message describes the expected format, never the value.
      logger.error(`${error.message} The key vault is switched off.`)
      return null
    }
    throw error
  }
}
