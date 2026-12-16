export class RequestVersions {
  private versions = new Map<string, number>();

  next(resource: string): () => boolean {
    this.versions.set(resource, (this.versions.get(resource) ?? 0) + 1);
    return this.observe(resource);
  }

  observe(resource: string): () => boolean {
    const version = this.versions.get(resource);
    return () => this.versions.get(resource) === version;
  }

  async read<T>(
    resource: string,
    request: () => Promise<T>,
    apply: (value: T) => void,
    active = () => true,
  ): Promise<void> {
    const current = this.next(resource);
    try {
      const value = await request();
      if (active() && current()) apply(value);
    } catch (error) {
      if (active() && current()) throw error;
    }
  }
}

export type GatewayRuntimeStatus = { running: boolean; revision: number };

export function applyGatewayStatus(
  snapshot: GatewayRuntimeStatus,
  previousRevision: number,
  render: (running: boolean) => void,
): number {
  if (!Number.isSafeInteger(snapshot.revision) || snapshot.revision <= previousRevision) {
    return previousRevision;
  }
  render(snapshot.running);
  return snapshot.revision;
}
