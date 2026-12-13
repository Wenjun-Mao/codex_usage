import type { AgentClient } from "./agentClient";
import type { AgentStatus } from "./types";

export interface ObservedStatus {
  client: AgentClient;
  status: AgentStatus;
}

/** Order asynchronous status, capture and setup work across collector changes. */
export class CollectorContext {
  private revision = 0;
  private statusSerial = 0;
  private replacing = false;
  private captures = new Map<string, { count: number; latest?: ObservedStatus }>();

  get generation(): number { return this.revision; }
  get ready(): boolean { return !this.replacing; }

  async change<T>(operation: () => Promise<T>, before: () => void,
    after: (generation: number) => Promise<void>): Promise<T> {
    this.replacing = true;
    this.captures = new Map();
    const generation = ++this.revision;
    try {
      before();
      return await operation();
    } finally {
      if (generation === this.revision) {
        this.replacing = false;
        await after(generation);
      }
    }
  }

  matches(generation: number): boolean {
    return this.ready && generation === this.revision;
  }

  statusTicket(): () => boolean {
    const generation = this.revision;
    const serial = ++this.statusSerial;
    return () => this.matches(generation) && serial === this.statusSerial;
  }

  holdCapture(collector: string): () => ObservedStatus | undefined {
    const captures = this.captures;
    const state = captures.get(collector) ?? { count: 0 };
    captures.set(collector, state);
    ++state.count;
    return () => {
      if (--state.count) return undefined;
      captures.delete(collector);
      return state.latest;
    };
  }

  deferWhileCapturing(client: AgentClient, status: AgentStatus): boolean {
    const state = this.captures.get(client.dashboardIdentity());
    if (state === undefined) return false;
    state.latest = { client, status };
    return true;
  }
}
