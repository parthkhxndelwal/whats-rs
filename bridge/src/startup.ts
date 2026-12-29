/**
 * Pure parsers for the startup stanzas WhatsApp Web reads after login.
 * Network work stays in wa.ts; keeping the payload shapes here makes them
 * testable without a socket.
 */
import { getBinaryNodeChild, reduceBinaryNodeToDictionary, type BinaryNode } from 'baileys';

export interface ServerProps {
  /** AB prop 10518: gate tctokens on 1:1 messages. */
  privacyTokenOn1to1: boolean;
  /** AB prop 9666: gate tctokens on profile picture IQs. */
  profilePicPrivacyToken: boolean;
  /** AB prop 14303: issue tctokens to LID instead of PN. */
  lidTrustedTokenIssueToLid: boolean;
}

export interface AbPropsSnapshot {
  hash?: string;
  serverProps: Partial<ServerProps>;
}

const booleanValue = (value: string | undefined): boolean | undefined =>
  value === undefined ? undefined : value === 'true' || value === '1';

/** Read the fields Baileys' fetchProps normally extracts, from an `abt` reply. */
export function parseAbProps(node: BinaryNode | undefined | null): AbPropsSnapshot | undefined {
  const propsNode = node && getBinaryNodeChild(node, 'props');
  if (!propsNode) return undefined;
  const props = reduceBinaryNodeToDictionary(propsNode, 'prop');
  const read = (code: string, name: string) => props[code] ?? props[name];
  const snapshot: AbPropsSnapshot = { serverProps: {} };
  if (typeof propsNode.attrs?.hash === 'string' && propsNode.attrs.hash) snapshot.hash = propsNode.attrs.hash;
  const privacyToken = booleanValue(read('10518', 'privacy_token_sending_on_all_1_on_1_messages'));
  if (privacyToken !== undefined) snapshot.serverProps.privacyTokenOn1to1 = privacyToken;
  const profilePic = booleanValue(read('9666', 'profile_scraping_privacy_token_in_photo_iq'));
  if (profilePic !== undefined) snapshot.serverProps.profilePicPrivacyToken = profilePic;
  const lidIssue = booleanValue(read('14303', 'lid_trusted_token_issue_to_lid'));
  if (lidIssue !== undefined) snapshot.serverProps.lidTrustedTokenIssueToLid = lidIssue;
  return snapshot;
}

/** Read the account's default disappearing-message duration from its IQ reply. */
export function parseDisappearingMode(node: BinaryNode | undefined | null): number | undefined {
  const child = node && getBinaryNodeChild(node, 'disappearing_mode');
  const raw = child?.attrs?.duration;
  if (typeof raw !== 'string' || !/^\d+$/.test(raw)) return undefined;
  const seconds = Number(raw);
  return Number.isSafeInteger(seconds) ? seconds : undefined;
}
