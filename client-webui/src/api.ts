import type { BlobId, CacheTier, ClientNode, NodeId, NodeType, SortOrder, SyncSummary } from './types';

const BASE = '/api';

async function request<T>(path: string, init?: RequestInit): Promise<T> {
    const res = await fetch(`${BASE}${path}`, init);
    if (!res.ok) {
        const body = await res.json().catch(() => ({ error: res.statusText }));
        throw new Error(body.error || res.statusText);
    }
    return res.json();
}

function json(body: unknown): RequestInit {
    return {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
    };
}

function patch(body: unknown): RequestInit {
    return {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
    };
}

export const api = {
    // 节点
    listRoots: () => request<ClientNode[]>('/nodes/roots'),
    getNode: (id: NodeId) => request<ClientNode>(`/nodes/${id}`),
    listChildren: (id: NodeId) => request<ClientNode[]>(`/nodes/${id}/children`),
    createNode: (parentId: NodeId | null, name: string, nodeType: NodeType) =>
        request<ClientNode>('/nodes', json({ parent_id: parentId, name, node_type: nodeType })),
    updateNode: (id: NodeId, update: {
        name?: string;
        remark?: string | null;
        tags?: string[];
        rating?: number | null;
        sort_order?: SortOrder;
    }) => request<ClientNode>(`/nodes/${id}`, patch(update)),
    moveNode: (id: NodeId, newParentId: NodeId | null) =>
        request<void>(`/nodes/${id}/move`, json({ new_parent_id: newParentId })),
    deleteNode: (id: NodeId) =>
        request<{ deleted: number }>(`/nodes/${id}`, { method: 'DELETE' }),

    // 搜索和标签
    search: (params: {
        q?: string;
        min_rating?: number;
        has_rating?: boolean;
        tags?: string;
    }) => {
        const qs = new URLSearchParams();
        if (params.q) qs.set('q', params.q);
        if (params.min_rating) qs.set('min_rating', String(params.min_rating));
        if (params.has_rating) qs.set('has_rating', 'true');
        if (params.tags) qs.set('tags', params.tags);
        return request<ClientNode[]>(`/search?${qs}`);
    },
    listTags: () => request<string[]>('/tags'),

    // Blob URL
    blobUrl: (id: BlobId) => `${BASE}/blobs/${id}`,
    thumbnailUrl: (id: BlobId) => `${BASE}/blobs/${id}/thumbnail`,
    resampledUrl: (id: BlobId) => `${BASE}/blobs/${id}/resampled`,

    // 导入
    importDir: (sourcePath: string, parentId?: NodeId) =>
        request<{ imported: number }>('/import', json({ source_path: sourcePath, parent_id: parentId })),

    // 同步
    triggerSync: () => request<SyncSummary>('/sync/trigger', { method: 'POST' }),
    syncStatus: () => request<SyncSummary>('/sync/status'),

    // Pin 级别（文件夹和文件均可设置，本地状态，立即生效）
    setPinLevel: (id: NodeId, level: CacheTier) =>
        request<void>(`/nodes/${id}/pin-level`, patch({ pin_level: level })),
};
