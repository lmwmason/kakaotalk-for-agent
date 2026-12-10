import { eventStream, invoke } from '../transport';

import { ChannelListItem, ClientStatus, KiwiTalkEvent } from '../_types';

export function created(): Promise<boolean> {
  return invoke('plugin:client|created');
}

export function create(status: ClientStatus): Promise<number> {
  return invoke('plugin:client|create', { status });
}

export function destroy(): Promise<void> {
  return invoke('plugin:client|destroy');
}

export function getChannelList(): Promise<[string, ChannelListItem][]> {
  return invoke('plugin:client|channel_list');
}

export const createMainEventStream = (): AsyncGenerator<KiwiTalkEvent> => eventStream<KiwiTalkEvent>();
