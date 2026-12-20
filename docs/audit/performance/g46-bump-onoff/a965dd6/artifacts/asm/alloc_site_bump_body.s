	.def	_ZN14skeleton_infra10alloc_site9AllocSite4bump17ha6f7d172f9f97facE;
	.scl	2;
	.type	32;
	.endef
	.section	.text,"xr",one_only,_ZN14skeleton_infra10alloc_site9AllocSite4bump17ha6f7d172f9f97facE,unique,12
	.globl	_ZN14skeleton_infra10alloc_site9AllocSite4bump17ha6f7d172f9f97facE
	.p2align	4
_ZN14skeleton_infra10alloc_site9AllocSite4bump17ha6f7d172f9f97facE:
	movzbl	_ZN14skeleton_infra10alloc_site14GLOBAL_ENABLED17h9b10a7b31fccbfb9E.0(%rip), %eax
	testb	%al, %al
	je	.LBB12_3
	movzbl	24(%rcx), %eax
	testb	%al, %al
	je	.LBB12_3
	lock		incq	16(%rcx)
.LBB12_3:
	retq
