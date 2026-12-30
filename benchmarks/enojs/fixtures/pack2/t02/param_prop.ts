class Box { constructor(public readonly id: number, private tag: string) {} label() { return `${this.tag}:${this.id}`; } }
console.log("PARAM_OK", new Box(7, "ok").label());
