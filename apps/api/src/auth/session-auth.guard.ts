// Guard for routes that need a signed-in user.
//
// It finds the access token (Authorization: Bearer header, else the
// lokkstep_session cookie), verifies it, and stores the user on the request
// for @CurrentUser(). A missing or bad token ends the request with a 401
// JSON body before the route handler runs.
import {
  type CanActivate,
  type ExecutionContext,
  Injectable,
  UnauthorizedException,
} from '@nestjs/common'
import { extractAccessToken } from './access-token.js'
import { AccessTokenVerifier, InvalidAccessTokenError } from './access-token.verifier.js'
import type { RequestWithUser } from './authenticated-user.js'

@Injectable()
export class SessionAuthGuard implements CanActivate {
  constructor(private readonly verifier: AccessTokenVerifier) {}

  async canActivate(context: ExecutionContext): Promise<boolean> {
    const request = context.switchToHttp().getRequest<RequestWithUser>()
    const token = extractAccessToken(request.headers)
    if (!token) throw new UnauthorizedException('Sign-in required: no access token was sent.')

    try {
      request.user = await this.verifier.verify(token)
      return true
    } catch (error) {
      // Turn token problems into 401 so clients know to refresh or sign in
      // again; anything else (503 when FusionAuth is down) passes through.
      if (error instanceof InvalidAccessTokenError) throw new UnauthorizedException(error.message)
      throw error
    }
  }
}
