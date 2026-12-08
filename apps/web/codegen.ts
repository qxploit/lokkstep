// GraphQL Code Generator config for the web app.
// Reads the API schema and every graphql(`...`) document written in src/,
// then emits typed documents into src/graphql/generated (run: bun run codegen).
import type { CodegenConfig } from '@graphql-codegen/cli'

const config: CodegenConfig = {
  // Hand-written schema for now; switch to '../../services/api/schema.graphql'
  // once the API exports it.
  schema: 'src/graphql/schema.graphql',
  // Only scan our own source, never the generated output.
  documents: ['src/**/*.{ts,tsx}', '!src/graphql/generated/**'],
  ignoreNoDocuments: true,
  generates: {
    'src/graphql/generated/': {
      // The client preset gives us a typed graphql() function: each document
      // carries its result and variables types, so urql infers them.
      preset: 'client',
      config: {
        // Matches tsconfig "verbatimModuleSyntax": type-only imports must say so.
        useTypeImports: true,
      },
    },
  },
}

export default config
