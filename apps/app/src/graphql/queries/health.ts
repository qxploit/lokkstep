// GraphQL documents about API health.
// Written with the generated graphql() function, so codegen gives each
// document exact result types (run `bun run codegen` after editing).
import { graphql } from '../generated'

/** Asks the API whether it runs and whether its database answers. */
export const ApiHealthQuery = graphql(`
  query ApiHealth {
    health {
      status
      database
      redis
    }
  }
`)
