import { invoke } from './transport';

import {
  FriendsUpdateResult,
  LoginDetailForm,
  LoginForm,
  LoginResult,
  LogonProfile,
  UserProfile,
  Response,
} from './_types';

export function defaultLoginForm(): Promise<LoginDetailForm> {
  return invoke('plugin:api|default_login_form');
}

export function logon(): Promise<boolean> {
  return invoke('plugin:api|logon');
}

export function autoLogin(): Promise<Response<boolean>> {
  return invoke('plugin:api|auto_login');
}

export function login(form: LoginForm, forced: boolean): Promise<Response<void>> {
  return invoke('plugin:api|login', { form, forced });
}

export function logout(): Promise<boolean> {
  return invoke('plugin:api|logout');
}

export type PasscodeTicket = { passcode: string; remainingSeconds: number };

/** Step 1 of new-device registration: returns the number to enter in KakaoTalk on the phone. */
export function requestPasscode(
  email: string,
  password: string,
  permanent: boolean,
): Promise<Response<PasscodeTicket>> {
  return invoke('plugin:api|request_passcode', { email, password, permanent });
}

/** Step 2: one check whether the phone approved. `Failure` with content -100 means "not yet". */
export function registerDevice(email: string, password: string): Promise<Response<void>> {
  return invoke('plugin:api|register_device', { email, password });
}

export function meProfile(): Promise<LogonProfile> {
  return invoke('plugin:api|me_profile');
}

export function friendProfile(id: string): Promise<UserProfile> {
  return invoke('plugin:api|friend_profile', { id });
}

export function updateFriends(friendIds: string[]): Promise<FriendsUpdateResult> {
  return invoke('plugin:api|update_friends', { friendIds });
}

export const loginWithResult = async (
  loginForm: LoginForm,
  forced = false,
): Promise<LoginResult> => {
  if (!loginForm?.email || !loginForm?.password) {
    return {
      type: 'Error',
      key: 'login.reason.required_id_password',
    };
  }

  let key: string;
  let newForced = false;
  let detail: unknown = null;
  try {
    const response = await login({
      email: loginForm.email,
      password: loginForm.password,
      saveEmail: loginForm.saveEmail,
      autoLogin: loginForm.autoLogin,
    }, forced);

    if (response.type === 'Success') return { type: 'Success' };

    if (response.content === -100) return { type: 'NeedRegister' };
    if (response.content === -101) newForced = true;

    key = `login.status.login.${response.content}`;
  } catch (e) {
    console.error(e);
    key = 'login.unknown_error';
    detail = e;
  }

  return {
    type: 'Error',
    key,
    forced: newForced,
    detail,
  };
};
