// @CurrentUser(): injects the user that SessionAuthGuard verified into a
// route handler parameter. Only valid on routes protected by that guard.
import { createParamDecorator, type ExecutionContext } from '@nestjs/common'
import type { AuthenticatedUser, RequestWithUser } from './authenticated-user.js'

export const CurrentUser = createParamDecorator(
  (_data: unknown, context: ExecutionContext): AuthenticatedUser => {
    const user = context.switchToHttp().getRequest<RequestWithUser>().user
    // Reaching this without a user means the guard is missing on the route.
    if (!user) throw new Error('@CurrentUser() used on a route without SessionAuthGuard')
    return user
  },
)
