/**
 * Role gate for the embedded ADE workspace (DEC-0093 §3, DEC-0249).
 *
 * Non-developer roles (requester, reviewer, approver) never see the ADE menu or terminal controls.
 * Access is fail-closed: until roles are loaded from the server, access stays false.
 */
export const ADE_ALLOWED_ROLES = ['assignee', 'operator', 'master_admin'] as const;

const ALLOWED_SET = new Set<string>(ADE_ALLOWED_ROLES);

export function canAccessAde(roles: readonly string[] | null | undefined): boolean {
  if (!roles || roles.length === 0) return false;
  return roles.some((role) => ALLOWED_SET.has(role));
}
