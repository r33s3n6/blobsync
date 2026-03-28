import type { Node, ImportResult, SortOrder } from "./types";

const BASE = "/api";

async function request<T>(path: string, init?: RequestInit): Promise<T> {
    const resp = await fetch(`${BASE}${path}`, init);
    if (!resp.ok) {
        const body = await resp.text();
        throw new Error(`API ${resp.status}: ${body}`);
    }
    return resp.json();
}

function jsonPost<T>(path: string, body: unknown): Promise<T> {
    return request(path, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
    });
}

function jsonPatch<T>(path: string, body: unknown): Promise<T> {
    return request(path, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
    });
}

export const api = {
    listRoots(): Promise<Node[]> {
        return request("/nodes/roots");
    },

    getNode(id: string): Promise<Node> {
        return request(`/nodes/${id}`);
    },

    listChildren(parentId: string): Promise<Node[]> {
        return request(`/nodes/${parentId}/children`);
    },

    createFolder(name: string, parentId?: string | null): Promise<Node> {
        return jsonPost("/nodes", {
            name,
            node_type: "Folder",
            parent_id: parentId ?? null,
        });
    },

    updateNode(
        id: string,
        update: {
            name?: string;
            sort_order?: SortOrder;
            remark?: string | null;
            tags?: string[];
            rating?: number | null;
        }
    ): Promise<Node> {
        return jsonPatch(`/nodes/${id}`, update);
    },

    moveNode(id: string, parentId: string | null): Promise<void> {
        return jsonPost(`/nodes/${id}/move`, { parent_id: parentId });
    },

    deleteNode(id: string): Promise<void> {
        return request(`/nodes/${id}`, { method: "DELETE" });
    },

    async uploadFiles(files: FileList, parentId?: string | null): Promise<Node[]> {
        const form = new FormData();
        if (parentId) {
            form.append("parent_id", parentId);
        }
        for (const f of files) {
            form.append("file", f);
        }
        return request("/upload", { method: "POST", body: form });
    },

    importDirectory(sourcePath: string, parentId?: string | null): Promise<ImportResult> {
        return jsonPost("/import", {
            source_path: sourcePath,
            parent_id: parentId ?? null,
        });
    },

    search(params: {
        q?: string;
        min_rating?: number;
        has_rating?: boolean;
        tags?: string;
        sort?: string;
    }): Promise<Node[]> {
        const qs = new URLSearchParams();
        for (const [k, v] of Object.entries(params)) {
            if (v !== undefined && v !== "") qs.set(k, String(v));
        }
        return request(`/search?${qs}`);
    },

    blobUrl(blobId: string): string {
        return `${BASE}/blobs/${blobId}`;
    },
};
